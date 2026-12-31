package telemetry_test

import (
	"context"
	"io"
	"log"
	"maps"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/otel/go/telemetrytest"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/extensions/sign-in/go/signintest"
	"github.com/amsokol/unisono/library/go/unisono"
)

const (
	// As whom the program signs in, and by what. Nobody else may read the second.
	client = "library-nightly"
	secret = "a-secret-of-the-program"

	// slow is how long the issuer takes, which is long enough for another call to come meanwhile.
	slow = 200 * time.Millisecond

	document = "client GET /issuer/.well-known/openid-configuration"
	waits    = "internal wait for the issuer"
)

// Its key takes a while to make, so there is one for all tests.
var key = sync.OnceValue(func() *signintest.Key { return signintest.NewKey("one") })

// inItsOwnName takes a copy in the name of the program.
type inItsOwnName struct {
	booksv1.UnimplementedBooksServiceHandler

	copies booksv1.CopiesServiceClient
	own    *signin.OwnToken
}

func (inItsOwnName) FindBooks(context.Context, *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	return &booksv1.FindBooksResponse{}, nil
}

func (i inItsOwnName) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	if _, err := i.copies.TakeCopy(i.own.During(ctx), booksv1.TakeCopyRequest_builder{Id: proto.String(request.GetId())}.Build()); err != nil {
		return nil, err
	}
	return booksv1.GetBookResponse_builder{Book: book("A title")}.Build(), nil
}

// taken gives a copy at once.
type taken struct {
	booksv1.UnimplementedCopiesServiceHandler
}

func (taken) TakeCopy(context.Context, *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	return booksv1.TakeCopyResponse_builder{Book: book("A title")}.Build(), nil
}

// issuer starts one whose tokens hold for so long.
func issuer(t *testing.T, lasts time.Duration) *signintest.Issuer {
	t.Helper()
	issuer := signintest.Start(t, "library", "an-agent")
	issuer.Publish(key().Published())
	issuer.Know(client, secret, key(), lasts)
	return issuer
}

// signsIn gives the address of a program that asks the issuer: for its keys, and for tokens in this way. The keys are read
// at this address, or where the issuer says.
func (w *watched) signsIn(t *testing.T, keys string, issuer *signintest.Issuer, own *signin.OwnToken) string {
	t.Helper()
	signIn, err := signin.New(signin.Settings{Issuer: issuer.URL, Audience: "library", MCPAddress: "http://library.test/mcp", Keys: keys})
	if err != nil {
		t.Fatal(err)
	}
	program := ofTheBooks(t, w.sends.Calls(), unisono.LogCalls(), signIn, anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled}})
	copies := component(t, program, func(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, taken{}) })
	logic := inItsOwnName{copies: booksv1.NewCopiesServiceClient(program.Nearby(copies)), own: own}
	return open(t, program, component(t, program, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, logic) }))
}

// annaCalls lets Anna call the method in this chain, and gives the status of the answer.
func annaCalls(t *testing.T, address string, issuer *signintest.Issuer, method string, number int) int {
	t.Helper()
	input := `{"id":"a-book"}`
	if method == findBooks {
		input = "{}"
	}
	_, parent := chain(number, "01")
	status, _ := call(t.Context(), t, address+"/"+method, input,
		map[string]string{"Traceparent": parent, "Authorization": "Bearer " + key().Sign(issuer.Claims())})
	return status
}

// annaCallsTwice lets the second call come while the issuer still answers the first.
func annaCallsTwice(t *testing.T, address string, issuer *signintest.Issuer, method string, numbers ...int) {
	t.Helper()
	var both sync.WaitGroup
	for _, number := range numbers {
		both.Go(func() {
			if status := annaCalls(t, address, issuer, method, number); status != http.StatusOK {
				t.Errorf("%d: %d", number, status)
			}
		})
		time.Sleep(slow / 4)
	}
	both.Wait()
}

// asks gives the steps with these names, so many places further in.
func asks(depth int, questions ...string) []string {
	var steps []string
	for _, step := range questions {
		steps = append(steps, strings.Repeat("  ", depth)+"test "+step)
	}
	return steps
}

func (w *watched) sees(t *testing.T, number int, steps ...[]string) []telemetrytest.Step {
	t.Helper()
	id, _ := chain(number, "")
	return w.expect(t, id, slices.Concat(steps...)...)
}

// Else whoever looks for what a call waited for finds nothing, also when it was another call that asked.
func TestACallThatWaitsForTheKeysOfTheIssuerHasAStepForIt(t *testing.T) { //nolint:paralleltest // See watch.
	seen, issuer := watch(t), issuer(t, time.Minute)
	address := seen.signsIn(t, "", issuer, signin.NewOwnToken(issuer.URL, client, secret))
	issuer.AnswerAfter(slow)
	annaCallsTwice(t, address, issuer, findBooks, 20, 21)
	if asked := issuer.Asked(); asked != 1 {
		t.Errorf("it was asked %d times", asked)
	}
	if status := annaCalls(t, address, issuer, findBooks, 22); status != http.StatusOK {
		t.Error(status)
	}
	method := asks(0, "server "+findBooks)
	steps := seen.sees(t, 20, method, asks(1, document, "client GET /issuer/keys"))
	if took := named(t, steps, "GET /issuer/keys").Took; took < slow {
		t.Errorf("%+v", steps)
	}
	steps = seen.sees(t, 21, method, asks(1, waits))
	if took := named(t, steps, "wait for the issuer").Took; took < slow/2 {
		t.Errorf("%+v", steps)
	}
	seen.sees(t, 22, method)
}

// ownName is how a call goes that needs a token of the program, with these questions to the issuer.
func ownName(questions ...string) []string {
	return slices.Concat(asks(0, "server "+getBook), asks(1, "client "+takeCopy), asks(2, questions...), asks(2, "server "+takeCopy))
}

func TestACallThatWaitsForATokenOfTheProgramHasAStepForIt(t *testing.T) { //nolint:paralleltest // See watch.
	seen, issuer := watch(t), issuer(t, time.Minute)
	address := seen.signsIn(t, "", issuer, signin.NewOwnToken(issuer.URL, client, secret))
	// It reads the keys.
	annaCalls(t, address, issuer, findBooks, 30)
	issuer.AnswerAfter(slow)
	annaCallsTwice(t, address, issuer, getBook, 31, 32)
	if asked := issuer.AskedForTokens(); asked != 1 {
		t.Errorf("it was asked %d times", asked)
	}
	annaCalls(t, address, issuer, getBook, 33)
	token := named(t, seen.sees(t, 31, ownName(document, "client POST /issuer/token")), "POST /issuer/token")
	port := issuer.URL[strings.LastIndex(issuer.URL, ":")+1 : strings.LastIndex(issuer.URL, "/")]
	expected := map[string]string{
		"http.request.method": "POST", "http.response.status_code": "200", "server.address": "127.0.0.1", "server.port": port,
	}
	if token.Took < slow || !maps.Equal(token.Attributes, expected) {
		t.Errorf("%+v", token)
	}
	seen.sees(t, 32, ownName(waits))
	seen.sees(t, 33, ownName())
}

const noTokenOfItsOwn = "the program gets no token of its own"

// lineOf gives the line of the log with this text in a chain.
func (w *watched) lineOf(t *testing.T, number int, text string) telemetrytest.Line {
	t.Helper()
	id, _ := chain(number, "")
	_, lines := w.of(t, id, 0, 1)
	at := slices.IndexFunc(lines, func(line telemetrytest.Line) bool { return line.Text == text })
	if at < 0 {
		t.Fatalf("no %q in %+v", text, lines)
	}
	return lines[at]
}

// The line of the log says why, and belongs to the call that could not go on.
func TestAnIssuerThatGivesNoTokenIsAStepThatHasFailed(t *testing.T) { //nolint:paralleltest // See watch.
	const noDocument, noToken = "client GET /.well-known/openid-configuration!", "client POST /issuer/token!"
	seen, signsIn := watch(t), issuer(t, time.Minute)
	refuses, isLate := issuer(t, time.Minute), issuer(t, time.Minute)
	refuses.KnowNobody()
	isLate.AnswerAfter(time.Minute)
	noIssuer := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(writer, "Welcome!") }))
	t.Cleanup(noIssuer.Close)
	breaksOff := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		writer.Header().Set("Content-Length", "100")
		writer.WriteHeader(http.StatusBadGateway)
	}))
	t.Cleanup(breaksOff.Close)
	isUnknown := httptest.NewUnstartedServer(http.NotFoundHandler())
	// It has something to say of a caller that does not trust it.
	isUnknown.Config.ErrorLog = log.New(io.Discard, "", 0)
	isUnknown.StartTLS()
	t.Cleanup(isUnknown.Close)
	for number, one := range map[int]struct {
		at, why   string
		questions []string
	}{
		40: {refuses.URL, "502", []string{document, noToken}},
		42: {"http://127.0.0.1:1", "connect", []string{noDocument}},
		44: {noIssuer.URL, "_OTHER", []string{noDocument}},
		46: {isLate.URL, "timeout", []string{document, noToken}},
		48: {"https://127.0.0.1", "connect", []string{noDocument}},
		50: {breaksOff.URL, "502", []string{noDocument}},
		52: {isUnknown.URL, "connect", []string{noDocument}},
		54: {strings.Replace(noIssuer.URL, "http:", "https:", 1), "connect", []string{noDocument}},
	} {
		address := seen.signsIn(t, "", signsIn, signin.NewOwnToken(one.at, client, secret))
		annaCalls(t, address, signsIn, findBooks, number)
		if status := annaCalls(t, address, signsIn, getBook, number+1); status != http.StatusServiceUnavailable {
			t.Errorf("%s: %d", one.why, status)
		}
		steps := seen.sees(t, number+1, asks(0, "server "+getBook+" unavailable!"), asks(1, "client "+takeCopy+" unavailable!"), asks(2, one.questions...))
		last := steps[slices.IndexFunc(steps, func(step telemetrytest.Step) bool { return step.HasFailed && strings.Contains(step.Name, " /") })]
		// The words are for the log: see below.
		if last.Attributes["error.type"] != one.why || last.Why != "" {
			t.Errorf("%s: %+v", one.why, last)
		}
		if one.at == "https://127.0.0.1" && last.Attributes["server.port"] != "443" {
			t.Errorf("%+v", last)
		}
		if line := seen.lineOf(t, number+1, noTokenOfItsOwn); line.Fields["rpc.method"] != getBook || line.Fields["why"] == "" {
			t.Errorf("%+v", line)
		}
	}
}

// Nobody waits for it, so it makes no step of any call longer.
func TestATokenThatIsRenewedBesideTheCallsIsAChainOfItsOwn(t *testing.T) { //nolint:paralleltest // See watch.
	const renews = "renew the token of the program"
	seen, issuer := watch(t), issuer(t, 3*time.Second)
	address := seen.signsIn(t, "", issuer, signin.NewOwnToken(issuer.URL, client, secret))
	annaCalls(t, address, issuer, getBook, 50)
	time.Sleep(1600 * time.Millisecond)
	issuer.AnswerAfter(slow)
	annaCalls(t, address, issuer, getBook, 51)
	var renewal telemetrytest.Step
	seen.Until(t, func() bool {
		at := slices.IndexFunc(seen.Steps(), func(step telemetrytest.Step) bool { return step.Name == renews })
		if at >= 0 {
			renewal = seen.Steps()[at]
		}
		return at >= 0
	})
	if renewal.Parent != "" {
		t.Errorf("%+v", renewal)
	}
	seen.expect(t, renewal.Chain, slices.Concat(asks(0, "internal "+renews), asks(1, document, "client POST /issuer/token"))...)
	for _, step := range seen.sees(t, 51, ownName()) {
		if step.Took >= slow {
			t.Errorf("%+v", step)
		}
	}
}

func TestNothingSaysATokenASecretOrWhatElseStandsInAnAddress(t *testing.T) { //nolint:paralleltest // See watch.
	seen, issuer := watch(t), issuer(t, time.Minute)
	const behind = "?key=in-the-address#of-the-end"
	given := strings.Replace(issuer.TokensURL(), "http://", "http://me:my-word@", 1) + behind
	address := seen.signsIn(t, "", issuer, signin.NewOwnToken(issuer.URL, client, secret, signin.GivenOutAt(given)))
	if status := annaCalls(t, address, issuer, getBook, 60); status != http.StatusOK {
		t.Error(status)
	}
	seen.sees(t, 60, asks(0, "server "+getBook), asks(1, document, "client GET /issuer/keys", "client "+takeCopy),
		asks(2, "client POST /issuer/token", "server "+takeCopy))

	// An error names the address too.
	nowhere := func(what string) string { return "http://me:my-word@127.0.0.1:1/" + what + behind }
	address = seen.signsIn(t, "", issuer, signin.NewOwnToken(issuer.URL, client, secret, signin.GivenOutAt(nowhere("token"))))
	annaCalls(t, address, issuer, getBook, 61)
	if why := seen.lineOf(t, 61, noTokenOfItsOwn).Fields["why"]; !strings.HasPrefix(why, "http://127.0.0.1:1/token: ") {
		t.Error(why)
	}
	address = seen.signsIn(t, nowhere("keys"), issuer, signin.NewOwnToken(issuer.URL, client, secret))
	annaCalls(t, address, issuer, findBooks, 62)
	if why := seen.lineOf(t, 62, "the keys of the issuer cannot be read").Fields["why"]; !strings.HasPrefix(why, "http://127.0.0.1:1/keys: ") {
		t.Error(why)
	}
	seen.sends.Finish()
	raw := seen.Raw()
	for _, hidden := range []string{secret, "eyJ", "earer", "my-word", "in-the-address", "of-the-end", signintest.Person} {
		if strings.Contains(raw, hidden) {
			t.Errorf("%s is said", hidden)
		}
	}
}
