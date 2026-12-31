package unisono_test

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"slices"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// What an extension does to a call, and what comes of its mistakes.

// lends sends a name along when the context has one, and lets nobody go out in the name of nobody.
type lends struct{ names }

func (lends) Send(ctx context.Context, header *connect.Header) error {
	name, has := ctx.Value(nameKey{}).(string)
	if has {
		header.Set("Name", name)
		header.Add("Shelf", "of "+name)
	}
	if name == "nobody" {
		return fmt.Errorf("in vain: %w", connect.NewError(connect.CodeUnavailable, "There is no such name."))
	}
	return nil
}

// The logic may keep the headers of its calls for the next one, and what the extensions have added to one call is
// none of these: the next one would go out in the name of somebody else.
func TestWhatAnExtensionSendsGoesWithOneCallAlone(t *testing.T) {
	t.Parallel()
	program := around(t, lends{})
	for way, neighbour := range everyWay(t, program, component(t, program, whose{}.component)) {
		reader := booksv1.NewBooksServiceClient(neighbour)
		kept, info := connect.NewClientContext(t.Context())
		info.RequestHeader().Set("Shelf", "3")
		own := func(when string) {
			t.Helper()
			if header := info.RequestHeader(); header.Len() != 1 || !slices.Equal(header.Values("Shelf"), []string{"3"}) {
				t.Errorf("%s, %s: %v", way, when, header)
			}
		}
		for _, one := range []struct{ name, title string }{{"anna", "anna>" + getBook}, {"", ">" + getBook}, {"nobody", ""}, {"", ">" + getBook}} {
			ctx := kept
			if one.name != "" {
				ctx = context.WithValue(kept, nameKey{}, one.name)
			}
			answer, err := reader.GetBook(ctx, wanted("good"))
			if title := answer.GetBook().GetTitle(); title != one.title || (err == nil) != (title != "") {
				t.Errorf("%s, %q: %q, %v", way, one.name, title, err)
			}
			own("after " + one.name)
		}
		// One that the logic has given itself is there again too.
		info.RequestHeader().Set("Name", "of the logic")
		if _, err := reader.GetBook(context.WithValue(kept, nameKey{}, "anna"), wanted("good")); err != nil {
			t.Error(err)
		}
		if name := info.RequestHeader().Get("Name"); name != "of the logic" {
			t.Errorf("%s: %q", way, name)
		}
	}
	// An error of Connect says enough to the logic that has made the call.
	if said := logged.lines(t, map[string]string{"part": "unisono/problem", "types": "*fmt.wrapError, *connect.Error"}); len(said) > 0 {
		t.Errorf("%v", said)
	}
}

// finishes does its work to the end when nobody waits for it any more.
type finishes struct {
	booksv1.UnimplementedCopiesServiceHandler
	begun chan struct{}
	title string
}

func (f finishes) component(server *connect.Server) {
	booksv1.RegisterCopiesServiceHandler(server, f)
}

func (f finishes) TakeCopy(ctx context.Context, _ *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	f.begun <- struct{}{}
	<-unisono.HungUp(ctx)
	answer, err := logic{}.GetBook(ctx, wanted("good"))
	answer.GetBook().SetTitle(f.title)
	return booksv1.TakeCopyResponse_builder{Book: answer.GetBook()}.Build(), err
}

// What was to be written down has been written down, whichever way the call came.
func TestWorkThatIsDoneWithNobodyThereIsDone(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	for size, title := range map[string]string{"small": "A title", "large": strings.Repeat("A title. ", 200_000)} {
		work := finishes{begun: make(chan struct{}), title: title}
		there := component(t, program, work.component)
		clients := everyProtocol(t, open(t, program, there))
		clients["memory"] = program.Nearby(there)
		for protocol, client := range clients {
			ctx, leave := context.WithCancel(t.Context())
			go func() { <-work.begun; leave() }()
			if _, err := booksv1.NewCopiesServiceClient(client).TakeCopy(ctx, wantedCopy("good")); connect.CodeOf(err) != connect.CodeCanceled {
				t.Errorf("%s, %s: %v", size, protocol, err)
			}
			expected := []string{takeCopy + " ok"}
			switch protocol {
			case "MCP":
				expected = append(expected, "/mcp stopped canceled")
			case "memory":
				expected = append(expected, "here "+takeCopy+" canceled")
			}
			found := noted.all(t, len(expected))
			for at, step := range found {
				// Whoever has called hears it from the transport, and may do so before the context is looked at.
				found[at] = strings.Replace(step, "here "+takeCopy+" stopped", "here "+takeCopy, 1)
			}
			slices.Sort(found)
			if !slices.Equal(found, expected) {
				t.Errorf("%s, %s: %q", size, protocol, found)
			}
		}
	}
}

// passes gives on the error that a neighbour has given it, or one that is nothing of Connect.
type passes struct {
	unisono.BaseExtension

	books booksv1.BooksServiceClient
	in    string
	// waits is for the end of the call, and then it gives that on.
	waits bool
}

func (p passes) at(ctx context.Context, step string) error {
	if step != p.in {
		return nil
	}
	if p.waits {
		<-ctx.Done()
		return fmt.Errorf("the shelf: %w", ctx.Err())
	}
	if p.books == nil {
		return fmt.Errorf("%s: %w", private, io.ErrUnexpectedEOF)
	}
	_, err := p.books.GetBook(ctx, wanted("gone"))
	return err
}

func (p passes) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	return ctx, p.at(ctx, "InterceptHead")
}

func (p passes) InterceptUnary(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	if err := p.at(ctx, "InterceptUnary"); err != nil {
		return nil, err
	}
	return next(ctx, request)
}

func (p passes) Send(ctx context.Context, _ *connect.Header) error { return p.at(ctx, "Send") }

// It is as when the logic does so: whoever calls hears nothing of what the neighbour has said, and whoever follows
// the call hears the same as they do.
func TestAnErrorOfANeighbourThatAnExtensionGivesOn(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	other := library(t)
	const told = "Something that the method needs does not answer."
	for way, neighbour := range everyWay(t, other, component(t, other, logic{}.books)) {
		for _, step := range []string{"InterceptHead", "InterceptUnary"} {
			before := len(logged.lines(t, map[string]string{"msg": "an extension gave on an error of a neighbour", "code": "unavailable"}))
			program := around(t, reads{seen: noted}, passes{books: booksv1.NewBooksServiceClient(neighbour), in: step})
			there := component(t, program, logic{}.books)
			clients := everyProtocol(t, open(t, program, there))
			for protocol, client := range clients {
				_, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
				if said := asError(t, err); said.Code() != connect.CodeUnavailable || said.Message() != told {
					t.Errorf("%s, %s, %s: %v", way, step, protocol, err)
				}
				expected := []string{": " + told}
				if protocol == "MCP" && step == "InterceptUnary" {
					expected = append(expected, "no error")
				}
				noted.expect(t, way+", "+step+", "+protocol, expected...)
			}
			lines := logged.lines(t, map[string]string{"msg": "an extension gave on an error of a neighbour", "code": "unavailable", "part": "unisono/problem"})
			if len(lines) != before+len(clients) {
				t.Errorf("%s, %s: the log has %d lines of it", way, step, len(lines)-before)
			}
		}
	}
}

// Whoever calls hears nothing of it, so the log is all that can say where to look.
func TestTheLogSaysThatAnExtensionGaveAnErrorThatIsNotOfConnect(t *testing.T) {
	t.Parallel()
	const types = "*fmt.wrapError, *errors.errorString"
	lines := func(path string) int {
		return len(logged.lines(t, map[string]string{
			"msg": "an extension gave an error that tells whoever calls nothing", "part": "unisono/problem", "method": path, "types": types,
		}))
	}
	for _, step := range []string{"InterceptHead", "InterceptUnary", "Send"} {
		program := around(t, passes{in: step})
		there := component(t, program, logic{}.books)
		clients := everyProtocol(t, open(t, program, there))
		if step == "Send" {
			clients = map[string]*connect.Client{"memory": program.Nearby(there)}
		}
		for protocol, client := range clients {
			path := getBook
			if protocol == "MCP" && step == "InterceptHead" {
				path = "/mcp"
			}
			before := lines(path)
			_, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
			if connect.CodeOf(err) != connect.CodeUnknown || strings.Contains(err.Error(), private) {
				t.Errorf("%s, %s: %v", step, protocol, err)
			}
			if more := lines(path) - before; more != 1 {
				t.Errorf("%s, %s: the log has %d lines of it", step, protocol, more)
			}
		}
	}
}

func TestTheLogSaysNothingOfAnExtensionWhoseCallIsOver(t *testing.T) {
	t.Parallel()
	program := around(t, passes{in: "Send", waits: true})
	ctx, end := context.WithTimeout(t.Context(), 20*time.Millisecond)
	defer end()
	_, err := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, logic{}.books))).GetBook(ctx, wanted("good"))
	if connect.CodeOf(err) != connect.CodeDeadlineExceeded {
		t.Error(err)
	}
	if said := logged.lines(t, map[string]string{
		"part": "unisono/problem", "types": "*fmt.wrapError, context.deadlineExceededError", "method": getBook,
		"msg": "an extension gave an error that tells whoever calls nothing",
	}); len(said) > 0 {
		t.Errorf("%v", said)
	}
}

// Whoever closes a call twice may have begun to write the headers of the next one.
func TestTheHeadersOfTheLogicComeBackOnce(t *testing.T) {
	t.Parallel()
	program := around(t, lends{})
	for way, neighbour := range everyWay(t, program, component(t, program, whose{}.component)) {
		ctx, info := connect.NewClientContext(t.Context())
		stream, err := neighbour.CallClientStream(ctx, connect.Spec{Procedure: getBook})
		if err != nil {
			t.Fatal(err)
		}
		_ = stream.Close()
		info.RequestHeader().Set("Shelf", "4")
		if _ = stream.Close(); info.RequestHeader().Get("Shelf") != "4" {
			t.Errorf("%s: %v", way, info.RequestHeader())
		}
	}
}

// stamps gives a header back with every answer.
type stamps struct {
	unisono.BaseExtension
}

func (stamps) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	call.ResponseHeader.Set("Opened-Until", "18:00")
	return ctx, nil
}

func TestTheHeadersOfAnExtensionGoBackWithEveryAnswer(t *testing.T) {
	t.Parallel()
	program := around(t, stamps{})
	there := component(t, program, logic{}.books)
	address := open(t, program, there)
	clients := everyProtocol(t, address)
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		for _, id := range []string{"good", "of-nobody"} {
			ctx, info := connect.NewClientContext(t.Context())
			_, err := booksv1.NewBooksServiceClient(client).GetBook(ctx, wanted(id))
			if (err == nil) != (id == "good") || info.ResponseHeader().Get("Opened-Until") != "18:00" {
				t.Errorf("%s, %s: %v, %v", protocol, id, info.ResponseHeader(), err)
			}
		}
	}
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+"/mcp", strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"tools/list"}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Accept", "application/json, text/event-stream")
	answer, err := http.DefaultTransport.RoundTrip(request)
	if err != nil {
		t.Fatal(err)
	}
	if err := answer.Body.Close(); err != nil || answer.StatusCode != http.StatusOK || answer.Header.Get("Opened-Until") != "18:00" {
		t.Errorf("%d, %v, %v", answer.StatusCode, answer.Header, err)
	}
}

// minds notes that a call goes no further, and what it knows of it.
type minds struct {
	unisono.BaseExtension

	name            string
	refuses, breaks bool
	*seen
}

func (m minds) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	if m.refuses {
		return ctx, connect.NewError(connect.CodeUnauthenticated, "Sign in.")
	}
	return context.WithValue(ctx, nameKey{}, m.name), nil
}

func (m minds) Refused(ctx context.Context, _ *unisono.Call, why error) {
	if m.breaks {
		panic(private)
	}
	name, _ := ctx.Value(nameKey{}).(string)
	m.note(fmt.Sprintf("%s refused %s of %s", m.name, connect.CodeOf(why), name))
}

// Each one hears of it but the one that has refused it, with all that is known by then, and a mistake of one is none
// of whoever calls.
func TestAnExtensionThatBreaksKeepsARefusalFromNobody(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted}, minds{name: "outside", seen: noted}, minds{name: "between", breaks: true},
		minds{name: "inside", seen: noted}, minds{name: "last", refuses: true, seen: noted})
	for protocol, client := range everyProtocol(t, open(t, program, component(t, program, logic{}.books))) {
		_, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
		if said := asError(t, err); said.Code() != connect.CodeUnauthenticated || said.Message() != "Sign in." {
			t.Errorf("%s: %v", protocol, err)
		}
		path := getBook
		if protocol == "MCP" {
			path = "/mcp"
		}
		noted.expect(t, protocol, "inside refused unauthenticated of inside", "outside refused unauthenticated of inside", path+" unauthenticated")
	}
}

// remembers notes a header of each call that comes.
type remembers struct {
	unisono.BaseExtension

	*seen
}

func (r remembers) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	r.note(call.Path + " from " + call.Header.Get("Shelf"))
	return ctx, nil
}

func TestWhoeverFollowsACallThatNeverCameToItsMethodHasItsHeaders(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, remembers{seen: noted})
	address := open(t, program, component(t, program, logic{}.books))
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+getBook, strings.NewReader("{}"))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", "text/plain")
	request.Header.Set("Shelf", "3")
	if said := answerTo(t, request); !strings.HasPrefix(said, "415 ") {
		t.Error(said)
	}
	noted.expect(t, "a form that nobody knows", getBook+" from 3")
}

// The method and the number of a call are two things: LogCalls gives only the number.
func TestALineHasItsMethodAlsoWithoutALineForEachCall(t *testing.T) {
	t.Parallel()
	var lines journalOfTests
	log := slog.New(unisono.NewLogHandler(slog.NewJSONHandler(&lines, nil)))
	program := library(t)
	there := component(t, program, speaks{log: log}.component)
	clients := everyProtocol(t, open(t, program, there))
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		if _, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good")); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
	}
	said := lines.lines(t, map[string]string{"msg": "at work", "method": getBook})
	if len(said) != len(clients) || slices.ContainsFunc(said, func(line map[string]string) bool { _, has := line["trace"]; return has }) {
		t.Errorf("%v", said)
	}
}

func TestTheEndOfACallHasACode(t *testing.T) {
	t.Parallel()
	for code, how := range map[string]unisono.End{
		"ok":        {},
		"not_found": {Err: connect.NewError(connect.CodeNotFound, "Gone.")},
		"canceled":  {Err: connect.NewError(connect.CodeCanceled, "The call broke off."), Stopped: true},
	} {
		if how.Code() != code {
			t.Errorf("%s: %s", code, how.Code())
		}
	}
	// None of them is an error for whoever asks package errors.
	if (unisono.End{}).Err != nil || errors.Is((unisono.End{}).Err, context.Canceled) {
		t.Error("an answer is an error")
	}
}
