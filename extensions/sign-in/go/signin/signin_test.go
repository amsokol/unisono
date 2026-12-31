package signin_test

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/extensions/sign-in/go/signintest"
	"github.com/amsokol/unisono/library/go/unisono"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// keeps takes the option of the journal, which nobody needs here.
type keeps struct{ unisono.BaseExtension }

func (keeps) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled}
}

var key = sync.OnceValue(func() *signintest.Key { return signintest.NewKey("current") })

// startIssuer starts one with a key.
func startIssuer(t *testing.T) *signintest.Issuer {
	t.Helper()
	issuer := signintest.Start(t, "library", "an-agent")
	issuer.Publish(key().Published())
	return issuer
}

// names writes down in whose name each call goes out, and how it ends.
type names struct {
	unisono.BaseExtension

	mu   sync.Mutex
	seen []string
}

func (n *names) FollowOut(ctx context.Context, _ *unisono.Outgoing) (context.Context, func(unisono.End)) {
	name := "nobody"
	if caller, err := signin.CallerOf(ctx); err == nil {
		name = caller.ID
	}
	if own, is := signin.OwnTokenOf(ctx); is {
		name = own.Client() + " for " + name
	}
	return ctx, func(how unisono.End) {
		n.mu.Lock()
		defer n.mu.Unlock()
		if how.Err != nil {
			name += " " + how.Err.Code().String()
		}
		n.seen = append(n.seen, name)
	}
}

// took gives what it has seen since the last time.
func (n *names) took() []string {
	n.mu.Lock()
	defer n.mu.Unlock()
	seen := n.seen
	n.seen = nil
	return seen
}

func newProgram(t *testing.T, issuer *signintest.Issuer, more ...unisono.Extension) (*unisono.Program, *signin.SignIn) {
	t.Helper()
	signIn, err := signin.New(signin.Settings{Issuer: issuer.URL, Audience: "library", MCPAddress: "https://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{booksv1.UnisonoContract()},
		append([]unisono.Extension{signIn, unisono.InputCheck(), keeps{}}, more...))
	if err != nil {
		t.Fatal(err)
	}
	return program, signIn
}

// shelf tells in the title of a book who has asked for it. The method that lets strangers in asks the neighbour in
// the way that the wanted title names.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler

	copies booksv1.CopiesServiceClient
	own    *signin.OwnToken
	// kept gets the context of a call for what goes on after it.
	kept chan context.Context
}

func (s shelf) books(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }

func (s shelf) taken(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, s) }

func book(title string) *booksv1.Book {
	id, author, genre, copies := "a-book", "Bram Stoker", booksv1.Genre_GENRE_NOVEL, int32(1)
	return booksv1.Book_builder{Id: &id, Title: &title, Author: &author, Genre: &genre, Copies: &copies}.Build()
}

func (s shelf) TakeCopy(ctx context.Context, _ *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	caller, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	return booksv1.TakeCopyResponse_builder{Book: book(caller.ID + " by " + caller.Client)}.Build(), nil
}

func (s shelf) FindBooks(ctx context.Context, request *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	wanted := booksv1.TakeCopyRequest_builder{Id: proto.String("a-book")}.Build()
	var title string
	switch request.GetTitle() {
	case "who":
		caller, err := signin.CallerOf(ctx)
		if err != nil {
			title = "a stranger"
			break
		}
		title = caller.ID
	case "later":
		s.kept <- ctx
		title = "later"
	case "own":
		ctx = s.own.During(ctx)
		fallthrough
	default:
		taken := make(chan error, 1)
		go func() {
			answer, err := s.copies.TakeCopy(ctx, wanted)
			title = answer.GetBook().GetTitle()
			taken <- err
		}()
		if err := <-taken; err != nil {
			return nil, err
		}
	}
	return booksv1.FindBooksResponse_builder{Books: []*booksv1.Book{book(title)}}.Build(), nil
}

func serve(t *testing.T, program *unisono.Program, component *unisono.Component, signIn *signin.SignIn) string {
	t.Helper()
	routes, err := program.Open(component)
	if err != nil {
		t.Fatal(err)
	}
	routes.Handle(signIn.Metadata())
	server := httptest.NewUnstartedServer(routes)
	server.Config.Protocols = &http.Protocols{}
	server.Config.Protocols.SetHTTP1(true)
	server.Config.Protocols.SetUnencryptedHTTP2(true)
	server.Start()
	t.Cleanup(server.Close)
	return server.URL
}

func put(t *testing.T, program *unisono.Program, services ...func(*connect.Server)) *unisono.Component {
	t.Helper()
	component, err := program.Component(services...)
	if err != nil {
		t.Fatal(err)
	}
	return component
}

func with(token string) connect.ClientInterceptor {
	return func(next connect.ClientFunc) connect.ClientFunc {
		return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
			if token != "" {
				info, _ := connect.CallInfoForClientContext(ctx)
				info.RequestHeader().Set("Authorization", token)
			}
			return next(ctx, spec)
		}
	}
}

// protocols gives a client for each, that sends this in the header `authorization`.
func protocols(address, header string) map[string]*connect.Client {
	newer := &http.Client{Transport: &http.Transport{Protocols: &http.Protocols{}}}
	newer.Transport.(*http.Transport).Protocols.SetUnencryptedHTTP2(true)
	return map[string]*connect.Client{
		"Connect":  connect.NewClient(connecthttp.NewTransport(http.DefaultClient, address), with(header)),
		"gRPC":     connect.NewClient(connecthttp.NewTransport(newer, address, connecthttp.WithGRPC()), with(header)),
		"gRPC-Web": connect.NewClient(connecthttp.NewTransport(http.DefaultClient, address, connecthttp.WithGRPCWeb()), with(header)),
		"MCP":      connect.NewClient(connectmcp.NewTransport(http.DefaultClient, address+"/mcp"), with(header)),
	}
}

func title(t *testing.T, client *connect.Client, wanted string) (string, error) {
	t.Helper()
	request := booksv1.FindBooksRequest_builder{Title: &wanted}.Build()
	answer, err := booksv1.NewBooksServiceClient(client).FindBooks(t.Context(), request)
	if err != nil {
		return "", err
	}
	return answer.GetBooks()[0].GetTitle(), nil
}

// The neighbour checks the token itself, wherever it lives, and no program calls in its own name unasked.
func TestANeighbourSeesTheSameCaller(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	issuer.Know("library-nightly", "a secret", key(), time.Hour)
	for way, neighbour := range waysTo(t, issuer, shelf{}.taken) {
		program, signIn := newProgram(t, issuer)
		readers := put(t, program, shelf{
			copies: booksv1.NewCopiesServiceClient(neighbour), own: signin.NewOwnToken(issuer.URL, "library-nightly", "a secret"),
		}.books)
		here := serve(t, program, readers, signIn)
		for protocol, client := range protocols(here, "Bearer "+key().Sign(issuer.Claims())) {
			for id, expected := range map[string]string{
				"who": "anna", "neighbour": "anna by an-agent", "own": "library-nightly by library-nightly",
			} {
				if said, err := title(t, client, id); err != nil || said != expected {
					t.Errorf("%s, %s, %s: %q, %v", way, protocol, id, said, err)
				}
			}
		}
		for protocol, client := range protocols(here, "") {
			if said, err := title(t, client, "who"); err != nil || said != "a stranger" {
				t.Errorf("%s, %s: %q, %v", way, protocol, said, err)
			}
			// The method lets strangers in, and its neighbour does not: it should have said so in its contract.
			if _, err := title(t, client, "neighbour"); connect.CodeOf(err) != connect.CodeInternal {
				t.Errorf("%s, %s: %v", way, protocol, err)
			}
			if said, err := title(t, client, "own"); err != nil || said != "library-nightly by library-nightly" {
				t.Errorf("%s, %s: %q, %v", way, protocol, said, err)
			}
		}
	}
}

// waysTo gives the ways to a component of a program, one in the memory of another program with the same extensions.
func waysTo(t *testing.T, issuer *signintest.Issuer, service func(*connect.Server), more ...unisono.Extension) map[string]*connect.Client {
	t.Helper()
	there, signIn := newProgram(t, issuer)
	address := serve(t, there, put(t, there, service), signIn)
	program, _ := newProgram(t, issuer, more...)
	connected, err := program.At(address)
	if err != nil {
		t.Fatal(err)
	}
	overMCP, err := program.At(address, unisono.OverMCP("/mcp"))
	if err != nil {
		t.Fatal(err)
	}
	return map[string]*connect.Client{
		"through memory": program.Nearby(put(t, program, service)), "over Connect": connected, "over MCP": overMCP,
	}
}

// It does so where it says it, and nowhere else: neither in the name of a person nor by mistake.
func TestAProgramCallsInItsOwnNameWhereItSaysSo(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	issuer.Know("library-nightly", "a secret", key(), time.Hour)
	seen := &names{}
	for way, neighbour := range waysTo(t, issuer, shelf{}.taken, seen) {
		own := signin.NewOwnToken(issuer.URL, "library-nightly", "a secret")
		unknown := signin.NewOwnToken(issuer.URL, "library-nightly", "another one")
		copies := booksv1.NewCopiesServiceClient(neighbour)
		for _, one := range []struct {
			ctx  context.Context //nolint:containedctx // It is the case.
			said string
			code connect.Code
			seen string
		}{
			// A job of the night belongs to no call.
			{own.During(t.Context()), "library-nightly by library-nightly", 0, "library-nightly for nobody"},
			{t.Context(), "", connect.CodeUnauthenticated, "nobody unauthenticated"},
			// Without a token the call does not go out.
			{unknown.During(t.Context()), "", connect.CodeUnavailable, "library-nightly for nobody unavailable"},
			// The one that is said last counts.
			{own.During(unknown.During(t.Context())), "library-nightly by library-nightly", 0, "library-nightly for nobody"},
		} {
			answer, err := copies.TakeCopy(one.ctx, booksv1.TakeCopyRequest_builder{Id: proto.String("a-book")}.Build())
			if said := answer.GetBook().GetTitle(); said != one.said || err != nil && connect.CodeOf(err) != one.code {
				t.Errorf("%s: %q, %v", way, said, err)
			}
			if seen := seen.took(); !slices.Equal(seen, []string{one.seen}) {
				t.Errorf("%s: %q, and not %q", way, seen, one.seen)
			}
		}
	}
	// In the middle of the call of a person both are known.
	program, signIn := newProgram(t, issuer, seen)
	readers := put(t, program, shelf{
		copies: booksv1.NewCopiesServiceClient(program.Nearby(put(t, program, shelf{}.taken))),
		own:    signin.NewOwnToken(issuer.URL, "library-nightly", "a secret"),
	}.books)
	ways := protocols(serve(t, program, readers, signIn), "Bearer "+key().Sign(issuer.Claims()))
	for wanted, expected := range map[string]string{"own": "library-nightly for anna", "neighbour": "anna"} {
		if _, err := title(t, ways["Connect"], wanted); err != nil {
			t.Error(err)
		}
		if seen := seen.took(); !slices.Equal(seen, []string{expected}) {
			t.Errorf("%q, and not %q", seen, expected)
		}
	}
}

// The issuer has new keys, and the neighbour has read them.
func TestATokenThatANeighbourHasRefusedIsNotUsedAgain(t *testing.T) {
	t.Parallel()
	issuer, now := startIssuer(t), signintest.NewKey("now")
	issuer.Know("library-nightly", "a secret", key(), time.Hour)
	ways := waysTo(t, issuer, shelf{}.taken)
	owns := map[string]*signin.OwnToken{}
	for way := range ways {
		owns[way] = signin.NewOwnToken(issuer.URL, "library-nightly", "a secret")
		if _, err := owns[way].Get(t.Context()); err != nil {
			t.Fatal(err)
		}
	}
	issuer.Know("library-nightly", "a secret", now, time.Hour)
	issuer.Publish(now.Published())
	// One that is new is not thrown away.
	time.Sleep(time.Second)
	for way, neighbour := range ways {
		copies, ctx := booksv1.NewCopiesServiceClient(neighbour), owns[way].During(t.Context())
		wanted := booksv1.TakeCopyRequest_builder{Id: proto.String("a-book")}.Build()
		if _, err := copies.TakeCopy(ctx, wanted); connect.CodeOf(err) != connect.CodeUnauthenticated {
			t.Errorf("%s: %v", way, err)
		}
		if _, err := copies.TakeCopy(ctx, wanted); err != nil {
			t.Errorf("%s: %v", way, err)
		}
	}
	if asked := issuer.AskedForTokens(); asked != 6 {
		t.Errorf("the issuer was asked %d times", asked)
	}
}

// The time of a call is over with it. What goes on in spite of that does so in the name of whoever has called, as long as
// their token holds, or in that of the program.
func TestWorkThatGoesOnAfterACall(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	issuer.Know("library-nightly", "a secret", key(), time.Hour)
	program, signIn := newProgram(t, issuer)
	copies := booksv1.NewCopiesServiceClient(program.Nearby(put(t, program, shelf{}.taken)))
	own := signin.NewOwnToken(issuer.URL, "library-nightly", "a secret")
	kept := make(chan context.Context, 1)
	readers := put(t, program, shelf{kept: kept}.books)
	token := "Bearer " + key().Sign(issuer.Claims())
	ways := protocols(serve(t, program, readers, signIn), token)
	ways["memory"] = program.Nearby(readers)
	for way, client := range ways {
		ctx, info := connect.NewClientContext(t.Context())
		if way == "memory" {
			info.RequestHeader().Set("Authorization", token)
		}
		request := booksv1.FindBooksRequest_builder{Title: proto.String("later")}.Build()
		if _, err := booksv1.NewBooksServiceClient(client).FindBooks(ctx, request); err != nil {
			t.Errorf("%s: %v", way, err)
			continue
		}
		over := <-kept
		<-over.Done()
		for expected, ctx := range map[string]context.Context{
			"": over, "anna by an-agent": context.WithoutCancel(over),
			"library-nightly by library-nightly": own.During(context.WithoutCancel(over)),
		} {
			answer, err := copies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: proto.String("a-book")}.Build())
			if said := answer.GetBook().GetTitle(); said != expected || expected == "" && connect.CodeOf(err) != connect.CodeCanceled {
				t.Errorf("%s: %q, %v", way, said, err)
			}
		}
	}
}

func TestAStrangerIsToldWhereToSignIn(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	program, signIn := newProgram(t, issuer)
	address := serve(t, program, put(t, program, shelf{}.taken), signIn)
	const where = `resource_metadata="https://library.test/.well-known/oauth-protected-resource/mcp"`
	for _, one := range []struct{ header, challenge string }{
		{"", "Bearer " + where}, {"Basic YTpi", "Bearer " + where}, {"Bearer nonsense", `Bearer error="invalid_token", ` + where},
	} {
		for _, path := range []string{"/library.books.v1.CopiesService/TakeCopy", "/mcp"} {
			for _, form := range []string{"application/json", "application/grpc-web"} {
				status, headers, _ := post(t, address+path, form, one.header)
				if said := headers.Get("Www-Authenticate"); said != one.challenge {
					t.Errorf("%s, %s, %q: %d, %q", path, form, one.header, status, said)
				}
				if form == "application/json" && status != http.StatusUnauthorized {
					t.Errorf("%s, %q: %d", path, one.header, status)
				}
			}
		}
	}
	request, err := http.NewRequestWithContext(t.Context(), http.MethodGet, address+"/.well-known/oauth-protected-resource/mcp", http.NoBody)
	if err != nil {
		t.Fatal(err)
	}
	_, headers, text := send(t, request)
	expected := fmt.Sprintf(`{"authorization_servers":[%q],"bearer_methods_supported":["header"],"resource":"https://library.test/mcp"}`, issuer.URL)
	if text != expected || headers.Get("Content-Type") != "application/json" {
		t.Errorf("%s", text)
	}
}

// A stranger may come in where the contract says so, and somebody whose token is not good is no stranger: they think
// that they are signed in, and would get an answer that is not for them.
func TestATokenThatIsNotGoodGetsInNowhere(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	program, signIn := newProgram(t, issuer)
	readers := put(t, program, shelf{}.books)
	expired := issuer.Claims()
	expired["exp"] = time.Now().Add(-time.Hour).Unix()
	for _, token := range []string{"Bearer " + key().Sign(expired), "Bearer nonsense", "Bearer"} {
		ways := protocols(serve(t, program, readers, signIn), token)
		ways["memory"] = connect.NewClient(behind{program.Nearby(readers)}, with(token))
		for protocol, client := range ways {
			said, err := title(t, client, "who")
			// A word alone is no token.
			if isNone := token == "Bearer"; isNone != (said == "a stranger") || !isNone && connect.CodeOf(err) != connect.CodeUnauthenticated {
				t.Errorf("%s, %.20s: %q, %v", protocol, token, said, err)
			}
		}
	}
}

// behind lets a client stand behind another one.
type behind struct{ client *connect.Client }

func (b behind) NewClientStream(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
	return b.client.CallClientStream(ctx, spec)
}

func TestAMethodThatDoesNotSayWhoMayCallIt(t *testing.T) {
	t.Parallel()
	_, signIn := newProgram(t, startIssuer(t))
	if err := signIn.Check(&unisono.Method{Path: "/library.books.v1.BooksService/GetBook"}); err == nil ||
		err.Error() != "it does not say who may call it: (unisono.signin.v1.callers)" {
		t.Error(err)
	}
}

// hears writes down how each call ends that comes.
type hears struct {
	unisono.BaseExtension

	ends chan string
}

func (h hears) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	return ctx, func(how unisono.End) {
		if call.Method != nil && strings.HasSuffix(call.Path, "/FindBooks") {
			h.ends <- fmt.Sprintf("%s %t", how.Code(), how.Stopped)
		}
	}
}

// The time that the token takes is a part of the time of the call, and nobody is told that something is away.
func TestACallWhoseTimeEndsWhileTheProgramSignsIn(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	issuer.Know("library-nightly", "a secret", key(), time.Hour)
	issuer.AnswerAfter(2 * time.Second)
	ends := hears{ends: make(chan string, 1)}
	program, signIn := newProgram(t, issuer, ends)
	readers := put(t, program, shelf{
		copies: booksv1.NewCopiesServiceClient(program.Nearby(put(t, program, shelf{}.taken))),
		own:    signin.NewOwnToken(issuer.URL, "library-nightly", "a secret"),
	}.books)
	for protocol, client := range protocols(serve(t, program, readers, signIn), "") {
		ctx, end := context.WithTimeout(t.Context(), 500*time.Millisecond)
		_, err := booksv1.NewBooksServiceClient(client).FindBooks(ctx, booksv1.FindBooksRequest_builder{Title: proto.String("own")}.Build())
		end()
		if connect.CodeOf(err) != connect.CodeDeadlineExceeded {
			t.Errorf("%s: %v", protocol, err)
		}
		// The program sees its own clock first, or that the caller has hung up.
		if how := <-ends.ends; how != "deadline_exceeded true" && how != "canceled true" {
			t.Errorf("%s: %s", protocol, how)
		}
	}
}

// Else it would be said of a call that is over that nobody could say whether its token is good.
func TestWhoeverHangsUpIsNotRefused(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	_, signIn := newProgram(t, issuer)
	ctx, hangUp := context.WithCancel(t.Context())
	hangUp()
	call := &unisono.Call{Method: &unisono.Method{}, Header: &connect.Header{}, ResponseHeader: &connect.Header{}}
	call.Header.Set("Authorization", "Bearer "+key().Sign(issuer.Claims()))
	if _, err := signIn.InterceptHead(ctx, call); !errors.Is(err, context.Canceled) || call.ResponseHeader.Len() != 0 {
		t.Errorf("%v, %v", err, call.ResponseHeader)
	}
}

func post(t *testing.T, address, form, authorization string) (int, http.Header, string) {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(`{"id":"a-book"}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", form)
	if authorization != "" {
		request.Header.Set("Authorization", authorization)
	}
	return send(t, request)
}

func send(t *testing.T, request *http.Request) (int, http.Header, string) {
	t.Helper()
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = answer.Body.Close() }()
	text, err := io.ReadAll(answer.Body)
	if err != nil {
		t.Fatal(err)
	}
	return answer.StatusCode, answer.Header, string(text)
}

func TestATokenThatIsNotExactlyRightIsRefused(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	program, signIn := newProgram(t, issuer)
	address := serve(t, program, put(t, program, shelf{}.taken), signIn) + "/library.books.v1.CopiesService/TakeCopy"
	key := key()
	changed := func(name string, value any) string {
		claims := issuer.Claims()
		claims[name] = value
		if value == nil {
			delete(claims, name)
		}
		return key.Sign(claims)
	}
	signed := func(algorithm string, more ...any) string {
		header := map[string]any{"alg": algorithm, "kid": key.ID}
		for at := 0; at < len(more); at += 2 {
			header[more[at].(string)] = more[at+1]
		}
		return key.SignWith(header, issuer.Claims())
	}
	now := time.Now().Unix()
	for what, one := range map[string]struct {
		token  string
		status int
	}{
		"that is right":                  {key.Sign(issuer.Claims()), 200},
		"for this program alone":         {changed("aud", "library"), 200},
		"that has just expired":          {changed("exp", now-30), 200},
		"that holds in a moment":         {changed("nbf", now+30), 200},
		"without a client":               {changed("azp", nil), 200},
		"that is none":                   {"nonsense", 401},
		"that is empty":                  {"", 401},
		"expired":                        {changed("exp", now-120), 401},
		"without an end":                 {changed("exp", nil), 401},
		"whose end is a text":            {changed("exp", "tomorrow"), 401},
		"not valid yet":                  {changed("nbf", now+120), 401},
		"of another issuer":              {changed("iss", "https://a.test"), 401},
		"without an issuer":              {changed("iss", nil), 401},
		"meant for somebody else":        {changed("aud", "account"), 401},
		"meant for nobody":               {changed("aud", nil), 401},
		"without a person":               {changed("sub", nil), 401},
		"whose person has no name":       {changed("sub", ""), 401},
		"not signed":                     {signed("none"), 401},
		"signed with the public key":     {signed("HS256"), 401},
		"signed as RS384":                {signed("RS384"), 401},
		"signed as PS256":                {signed("PS256"), 401},
		"that names no key":              {signed("RS256", "kid", ""), 401},
		"that wants more":                {signed("RS256", "crit", []string{"b64"}, "b64", false), 401},
		"signed by another of this name": {signintest.NewKey(key.ID).Sign(issuer.Claims()), 401},
		"signed with a key of nobody":    {signintest.NewKey("x").Sign(issuer.Claims()), 401},
	} {
		if status, _, text := post(t, address, "application/json", "Bearer "+one.token); status != one.status {
			t.Errorf("a token %s: %d %s", what, status, text)
		}
	}
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(`{"id":"a-book"}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header = http.Header{"Content-Type": {"application/json"}, "Authorization": {"Bearer " + key.Sign(issuer.Claims()), "Bearer x"}}
	if status, _, _ := send(t, request); status != http.StatusUnauthorized {
		t.Errorf("two tokens: %d", status)
	}
}

func TestOnlyAKeyThatSignsIsAccepted(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	program, signIn := newProgram(t, issuer)
	address := serve(t, program, put(t, program, shelf{}.taken), signIn) + "/library.books.v1.CopiesService/TakeCopy"
	signing, encrypting, silent := signintest.NewKey("signing"), signintest.NewKey("encrypting"), signintest.NewKey("silent")
	// An issuer may leave out what a key is for.
	withoutUse, otherUse := silent.Published(), encrypting.Published()
	delete(withoutUse, "use")
	otherUse["use"] = "enc"
	// Keys of a kind that the program does not know must not get in the way either.
	issuer.Publish(map[string]any{"kty": "new", "kid": "x", "n": 7}, otherUse, withoutUse, signing.Published())
	for key, expected := range map[*signintest.Key]int{signing: 200, silent: 200, encrypting: 401} {
		if status, _, _ := post(t, address, "application/json", "Bearer "+key.Sign(issuer.Claims())); status != expected {
			t.Errorf("%s: %d", key.ID, status)
		}
	}
	// Nobody gets in while the issuer does not say.
	issuer.Publish()
	time.Sleep(time.Second)
	status, headers, text := post(t, address, "application/json", "Bearer "+signintest.NewKey("new").Sign(issuer.Claims()))
	var said struct{ Code string }
	if err := json.Unmarshal([]byte(text), &said); err != nil || status != http.StatusServiceUnavailable || said.Code != "unavailable" ||
		headers.Get("Www-Authenticate") != "" {
		t.Errorf("%d %s", status, text)
	}
}

// As RFC 9728 has it. A gateway may have several programs behind one host.
func TestAnAgentFindsTheDocumentByTheAddressOfMCP(t *testing.T) {
	t.Parallel()
	for address, path := range map[string]string{
		"https://library.test/mcp": "/mcp", "https://library.test/mcp/": "/mcp", "http://127.0.0.1:8080/mcp/books": "/mcp/books",
		"https://mcp.library.test": "", "http://[::1]:8080/mcp": "/mcp",
	} {
		signIn, err := signin.New(signin.Settings{Issuer: "https://issuer.test", Audience: "library", MCPAddress: address})
		if err != nil {
			t.Errorf("%s: %v", address, err)
			continue
		}
		if pattern, _ := signIn.Metadata(); pattern != "GET /.well-known/oauth-protected-resource"+path {
			t.Errorf("%s: %s", address, pattern)
		}
		http.NewServeMux().Handle(signIn.Metadata())
	}
	for _, wrong := range []string{
		"", "/mcp", "library.test", "ftp://library.test/mcp", "https://:443/mcp", "https://somebody@library.test/mcp",
		"https://library.test/{mcp}", "https://library.test/a/../mcp", "https://library.test/./mcp", "https://library.test//mcp",
		"https://library.test/mcp?of=books", "https://library.test/a%2Fb", "https://library.test/mcp#a", `https://library".test/mcp`,
	} {
		_, err := signin.New(signin.Settings{Issuer: "https://issuer.test", Audience: "library", MCPAddress: wrong})
		if err == nil || !strings.HasPrefix(err.Error(), "the address of MCP looks like https://library.example/mcp, and this is ") {
			t.Errorf("%s: %v", wrong, err)
		}
	}
	for _, settings := range []signin.Settings{{Issuer: "https://issuer.test"}, {Audience: "library"}} {
		settings.MCPAddress = "https://library.test/mcp"
		if _, err := signin.New(settings); err == nil {
			t.Errorf("%+v", settings)
		}
	}
}

// rights is an extension of an application: who may call a method, and who sees that it is there, stands in the token.
type rights struct{ unisono.BaseExtension }

func (rights) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if call.Method == nil || has(ctx, "calls", call.Method) {
		return ctx, nil
	}
	return ctx, connect.NewError(connect.CodePermissionDenied, "You may not do this.")
}

func (rights) VisibleInMCP(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
	var seen []*unisono.Method
	for _, method := range methods {
		if has(ctx, "calls", method) || has(ctx, "sees", method) {
			seen = append(seen, method)
		}
	}
	return seen, nil
}

func has(ctx context.Context, right string, method *unisono.Method) bool {
	caller, err := signin.CallerOf(ctx)
	if err != nil {
		return false
	}
	methods, _ := caller.Claims[right].([]any)
	return slices.Contains(methods, any(method.Path[strings.LastIndex(method.Path, "/")+1:]))
}

// To see a method and to call it are two rights: whoever collects the tools of all programs sees them, and calls none.
func TestTwoPeopleSeeDifferentTools(t *testing.T) {
	t.Parallel()
	issuer := startIssuer(t)
	program, signIn := newProgram(t, issuer, rights{})
	address := serve(t, program, put(t, program, func(server *connect.Server) {
		booksv1.RegisterBooksServiceHandler(server, booksv1.UnimplementedBooksServiceHandler{})
		booksv1.RegisterOrdersServiceHandler(server, booksv1.UnimplementedOrdersServiceHandler{})
	}), signIn) + "/mcp"
	const books, orders = "The books of the library", "The wishes for books"
	for who, one := range map[string]struct {
		calls, sees   []string
		tools, called string
		about         []string
	}{
		"a reader":      {[]string{"FindBooks"}, nil, "FindBooks", "FindBooks", []string{books}},
		"an orderer":    {[]string{"FindBooks", "OrderBook"}, nil, "FindBooks OrderBook", "FindBooks OrderBook", []string{books, orders}},
		"the register":  {nil, []string{"FindBooks", "GetBook", "OrderBook", "GetOrder"}, "FindBooks GetBook GetOrder OrderBook", "", []string{books, orders}},
		"whoever comes": {nil, nil, "", "", nil},
	} {
		claims := issuer.Claims()
		claims["calls"], claims["sees"] = one.calls, one.sees
		agent := mcp.NewClient(&mcp.Implementation{Name: "agent", Version: "1"}, nil)
		session, err := agent.Connect(t.Context(), &mcp.StreamableClientTransport{
			Endpoint: address, DisableStandaloneSSE: true, HTTPClient: &http.Client{Transport: bearer(key().Sign(claims))},
		}, nil)
		if err != nil {
			t.Fatal(err)
		}
		about := session.InitializeResult().Instructions
		for _, words := range []string{books, orders} {
			if strings.Contains(about, words) != slices.Contains(one.about, words) {
				t.Errorf("%s is told %q", who, about)
			}
		}
		list, err := session.ListTools(t.Context(), nil)
		if err != nil {
			t.Fatal(err)
		}
		var tools, called []string
		for _, tool := range list.Tools {
			tools = append(tools, tool.Name)
		}
		// Whoever has heard of a tool elsewhere is refused by the same extension.
		for _, name := range []string{"FindBooks", "GetBook", "GetOrder", "OrderBook"} {
			answer, err := session.CallTool(t.Context(), &mcp.CallToolParams{Name: name, Arguments: map[string]any{}})
			if err != nil {
				t.Fatal(err)
			}
			if text, _ := answer.Content[0].(*mcp.TextContent); !answer.IsError || !strings.HasPrefix(text.Text, "permission_denied: ") {
				called = append(called, name)
			}
		}
		if strings.Join(tools, " ") != one.tools || strings.Join(called, " ") != one.called {
			t.Errorf("%s sees %q and calls %q", who, tools, called)
		}
		_ = session.Close()
	}
}

// bearer sends every call with this token.
type bearer string

func (b bearer) RoundTrip(request *http.Request) (*http.Response, error) {
	request = request.Clone(request.Context())
	request.Header.Set("Authorization", "Bearer "+string(b))
	return http.DefaultTransport.RoundTrip(request)
}
