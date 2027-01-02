package unisono_test

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// How many calls a program answers at once, and what becomes of the others.

const (
	inJSON    = "application/json"
	listTools = `{"jsonrpc":"2.0","id":1,"method":"tools/list"}`
)

// Also when nobody waits for the work of the others any more.
func TestACallWaitsUntilThereIsAPlaceForIt(t *testing.T) {
	t.Parallel()
	logic, _, _, clients := slowly(t, unisono.WithCallsAtOnce(2))
	for first, then := range map[string]string{"Connect": "MCP", "gRPC": "Connect", "MCP": "gRPC", "gRPC-Web": "Connect with GET"} {
		begun := time.Now()
		for range 2 {
			ctx, leave := context.WithCancel(t.Context())
			go func() { _ = asked(ctx, clients[first], takeCopy, "a-while") }()
			_ = soon(t, "the work", logic.begun)
			leave()
		}
		if err := asked(t.Context(), clients[then], getBook, "a-book"); err != nil {
			t.Errorf("%s, %s: %v", first, then, err)
		}
		_ = soon(t, "the last work", logic.begun)
		isAbout(t, first+", "+then, time.Since(begun), 200*time.Millisecond)
	}
}

func TestACallThatFindsNoPlaceIsToldToComeAgain(t *testing.T) {
	t.Parallel()
	const waits = 100 * time.Millisecond
	noted, told, logic := &seen{}, &seen{}, newSlow()
	program, err := unisono.NewProgram("library", "0.0.0", both,
		append([]unisono.Extension{follows{seen: noted}, minds{name: "it", seen: told}}, all...), unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(waits))
	if err != nil {
		t.Fatal(err)
	}
	address := open(t, program, component(t, program, logic.component))
	clients := everyProtocol(t, address)
	ctx, leave := context.WithCancel(t.Context())
	defer leave()
	go func() { _ = asked(ctx, clients["Connect"], getBook, "for-ever") }()
	_ = soon(t, "the work", logic.begun)
	for protocol, client := range clients {
		begun, path := time.Now(), getBook
		if protocol == "MCP" {
			path = "/mcp"
		}
		err := asError(t, asked(t.Context(), client, getBook, "a-book"))
		if err.Code() != connect.CodeUnavailable || err.Message() != "The program answers as many calls as it can. Try again later." {
			t.Errorf("%s: %v", protocol, err)
		}
		isAbout(t, protocol, time.Since(begun), waits)
		noted.expect(t, protocol, path+" unavailable")
		told.expect(t, protocol, "it refused unavailable of it")
	}
	for path, text := range map[string]string{getBook: `{"id":"a-book"}`, "/mcp": listTools} {
		if said := post(t, address+path, inJSON, text); !strings.HasPrefix(said, "503 ") || !strings.Contains(said, `"unavailable"`) {
			t.Errorf("%s: %s", path, said)
		}
	}
	if len(logged.lines(t, map[string]string{
		"level": "WARN", "part": "unisono/places", "msg": "the program answers as many calls as it can, and another one has come",
	})) == 0 {
		t.Error("the log says nothing of it")
	}
}

// Or a hundred strangers would keep everybody out by sending nothing.
func TestACallThatDoesNotArriveTakesNoPlace(t *testing.T) {
	t.Parallel()
	program := library(t, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
	address := open(t, program, component(t, program, newSlow().component))
	for _, path := range []string{getBook, "/mcp"} {
		_ = beginsToSend(t, address, http.MethodPost, path, inJSON)
	}
	time.Sleep(50 * time.Millisecond)
	for protocol, client := range everyProtocol(t, address) {
		if err := asked(t.Context(), client, getBook, "a-book"); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
	}
}

// Nobody is told that nothing came of their call while it is still carried out.
func TestNothingIsDoneForACallerWhoLeavesBeforeThereIsAPlace(t *testing.T) {
	t.Parallel()
	told, logic := &seen{}, newSlow()
	program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{minds{name: "it", seen: told}}, all...), unisono.WithCallsAtOnce(1))
	if err != nil {
		t.Fatal(err)
	}
	clients := everyProtocol(t, open(t, program, component(t, program, logic.component)))
	for protocol, client := range clients {
		for _, path := range []string{getBook, takeCopy} {
			for _, hangsUp := range []bool{true, false} {
				which := fmt.Sprintf("%s, %s, %t", protocol, path, hangsUp)
				first := make(chan error, 1)
				go func() { first <- asked(t.Context(), clients["Connect"], takeCopy, "deaf") }()
				_ = soon(t, "the first work", logic.begun)
				patiently(t, func(waits time.Duration) bool {
					// Whoever hangs up has much time left, or a busy machine might see the end of that first.
					limit, expected := time.Minute, connect.CodeCanceled
					if !hangsUp {
						limit, expected = waits, connect.CodeDeadlineExceeded
					}
					ctx, leave := context.WithTimeout(t.Context(), limit)
					defer leave()
					if hangsUp {
						time.AfterFunc(waits/2, leave)
					}
					if err := asked(ctx, client, path, "a-book"); connect.CodeOf(err) != expected {
						t.Errorf("%s: %v", which, err)
					}
					// Whoever waits no longer leaves too, and that may be known here a moment before the time is over.
					heard := told.all(t, 1)
					if len(heard) == 0 {
						// It has not even come.
						return false
					}
					if len(heard) != 1 || !strings.HasPrefix(heard[0], "it refused ") || hangsUp && heard[0] != "it refused canceled of it" {
						t.Errorf("%s: %q", which, heard)
					}
					return true
				})
				logic.goes <- struct{}{}
				if err := soon(t, "the first one", first); err != nil {
					t.Errorf("%s: %v", which, err)
				}
				time.Sleep(20 * time.Millisecond)
				if len(logic.begun) > 0 {
					t.Fatalf("%s: something was done", which)
				}
			}
		}
	}
}

// lingers lets the time of a call go by, or that of a message of MCP.
type lingers struct {
	unisono.BaseExtension
	atMCP bool
}

func (l lingers) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if (call.Method == nil) == l.atMCP {
		time.Sleep(100 * time.Millisecond)
	}
	return ctx, nil
}

// The extensions had let it in, so they hear of it although there was a place.
func TestACallWhoseTimeIsOverBeforeItsWorkIsToldToTheExtensions(t *testing.T) {
	t.Parallel()
	for _, atMCP := range []bool{false, true} {
		isToldThatItsTimeIsOver(t, atMCP)
	}
}

func isToldThatItsTimeIsOver(t *testing.T, atMCP bool) {
	t.Helper()
	told, logic := &seen{}, newSlow()
	program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{minds{name: "it", seen: told}, lingers{atMCP: atMCP}}, all...),
		unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
	if err != nil {
		t.Fatal(err)
	}
	address := open(t, program, component(t, program, logic.component))
	calls := map[string]string{"/mcp": `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-book"}}}`}
	if !atMCP {
		calls[takeCopy] = `{"id":"a-book"}`
	}
	for path, text := range calls {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+path, strings.NewReader(text))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", inJSON)
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Connect-Timeout-Ms", "50")
		if said := answerTo(t, request); !strings.Contains(said, "The time for the call was over before it began. Nothing was done.") {
			t.Errorf("%s: %s", path, said)
		}
		told.expect(t, path, "it refused deadline_exceeded of it")
	}
	if len(logic.begun) > 0 {
		t.Error("something was done")
	}
	for path, text := range calls {
		if said := post(t, address+path, inJSON, text); !strings.HasPrefix(said, "200 ") || strings.Contains(said, "isError") {
			t.Errorf("%s: the place is not free again: %s", path, said)
		}
	}
}

// The time that a call has waited for its place is a part of what its caller gives it.
func TestTheTimeOfACallDoesNotBeginAnewWithItsPlace(t *testing.T) {
	t.Parallel()
	// So long that a busy machine is not taken for the wait.
	const gives, waits = 20 * time.Second, 3 * time.Second
	var all sync.WaitGroup
	for protocol := range everyProtocol(t, "http://library.test") {
		all.Go(func() {
			logic, _, _, clients := slowly(t, unisono.WithCallsAtOnce(1))
			go func() { _ = asked(t.Context(), clients["Connect"], takeCopy, "deaf") }()
			<-logic.begun
			begun := time.Now()
			time.AfterFunc(waits, func() { logic.goes <- struct{}{} })
			ctx, end := context.WithTimeout(t.Context(), gives)
			defer end()
			if err := asked(ctx, clients[protocol], getBook, "a-book"); err != nil {
				t.Errorf("%s: %v", protocol, err)
				return
			}
			if until := (<-logic.begun).until.Sub(begun); until > gives+waits*2/3 {
				t.Errorf("%s: it has time until %s", protocol, until)
			}
		})
	}
	all.Wait()
}

// The one that needs its answer has the only place.
func TestANeighbourInTheSameProgramNeedsNoPlace(t *testing.T) {
	t.Parallel()
	slow, program := newSlow(), library(t, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
	second := component(t, program, asksSlowly{there: program.Nearby(component(t, program, slow.component))}.component)
	first := component(t, program, asksSlowly{there: program.Nearby(second)}.component)
	clients := everyProtocol(t, open(t, program, first))
	for protocol, client := range clients {
		for _, path := range []string{getBook, takeCopy} {
			if err := asked(t.Context(), client, path, "a-book"); err != nil {
				t.Errorf("%s, %s: %v", protocol, path, err)
			}
			_ = soon(t, "the work", slow.begun)
		}
	}
	// So it is for what no call has begun, such as a job of the night, and for all that this one needs.
	done := make(chan error, 1)
	go func() { done <- asked(t.Context(), clients["Connect"], getBook, "deaf") }()
	_ = soon(t, "the call that has the only place", slow.begun)
	if err := asked(t.Context(), program.Nearby(first), getBook, "a-book"); err != nil {
		t.Errorf("from inside: %v", err)
	}
	slow.goes <- struct{}{}
	if err := soon(t, "the end of the call", done); err != nil {
		t.Error(err)
	}
}

// They would hold memory for as long as they like.
func TestWhatNoMethodAnswersIsRefusedBeforeItIsRead(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	routes, err := program.Open(component(t, program, logic{}.books))
	if err != nil {
		t.Fatal(err)
	}
	address := serve(t, routes)
	// What an application puts in between may not let anybody say how long is read. The answer comes at once all the
	// same.
	behind := serve(t, http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		routes.ServeHTTP(struct{ http.ResponseWriter }{writer}, request)
	}))
	for _, one := range []struct{ verb, path, form, says string }{
		{http.MethodPost, "/library.books.v1.BooksService/Nothing", inJSON, "404 "},
		{http.MethodPost, takeCopy, inJSON, "404 "},
		{http.MethodPost, getBook, "text/plain", "415 "},
		{http.MethodPost, getBook, "application/grpc-web-text", "415 "},
		{http.MethodPost, getBook, "application/grpc+thrift", "415 "},
		{http.MethodGet, "/mcp", inJSON, "405 "},
		{http.MethodPost, "/mcp", "text/plain", "415 "},
		{http.MethodPost, "/mcp", "application/jsonp", "415 "},
	} {
		// Whoever waits for leave to send the rest is not told that they have it, and the connection does not wait either.
		polite := connects(t, address, fmt.Sprintf("%s %s HTTP/1.1\r\nHost: library.test\r\nContent-Type: %s\r\nContent-Length: 1000\r\nExpect: 100-continue\r\n\r\n",
			one.verb, one.path, one.form))
		if said := allOf(t, polite); !strings.HasPrefix(said, "HTTP/1.1 "+one.says) {
			t.Errorf("%s %s as %s with Expect: %s", one.verb, one.path, one.form, said)
		}
		_ = noted.all(t, 0)
		for _, address := range []string{address, behind} {
			begun, said := time.Now(), ""
			if call := beginsToSend(t, address, one.verb, one.path, one.form); address == behind {
				first := make([]byte, 1000)
				if _, err := call.Read(first); err != nil {
					t.Error(err)
				}
				said = string(first)
			} else {
				said = allOf(t, call)
			}
			if !strings.HasPrefix(said, "HTTP/1.1 "+one.says) {
				t.Errorf("%s %s as %s: %s", one.verb, one.path, one.form, said)
			}
			if took := time.Since(begun); took > 10*time.Second {
				t.Errorf("%s %s as %s: after %s", one.verb, one.path, one.form, took)
			}
			switch one.says {
			case "415 ":
				noted.expect(t, one.path+" as "+one.form, one.path+" invalid_argument")
			case "405 ":
				noted.expect(t, one.path+" as "+one.form, one.path+" ok")
			}
		}
	}
}

// What has come as a whole has cost its caller the time already, and the next call may come over the same connection.
func TestAConnectionIsKeptForTheNextCall(t *testing.T) {
	t.Parallel()
	program := library(t, unisono.WithLargestMessage(1000), unisono.WithLargestMessageOverMCP(1000))
	address := open(t, program, component(t, program, logic{}.books))
	client := &http.Client{Transport: &http.Transport{}}
	for _, one := range []struct{ path, form, text, says string }{
		{getBook, inJSON, `{"id":"good"}`, "200"},
		{getBook, inJSON, `{"id":"none-such-form"`, "400"},
		{getBook, "text/plain", "good", "415"},
		{takeCopy, inJSON, `{"id":"good"}`, "404"},
		{"/mcp", inJSON, listTools, "200"},
		{"/mcp", "text/plain", listTools, "415"},
	} {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+one.path, strings.NewReader(one.text))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", one.form)
		request.Header.Set("Accept", "application/json, text/event-stream")
		answer, err := client.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		said, _ := io.ReadAll(answer.Body)
		_ = answer.Body.Close()
		if !strings.HasPrefix(answer.Status, one.says) || answer.Close {
			t.Errorf("%s as %s: %s, ends: %t: %s", one.path, one.form, answer.Status, answer.Close, said)
		}
	}
}

// In the versions of MCP before 2025-06-18 one message may hold many calls, and all of them would have one place.
func TestAMessageOfManyCallsIsRefused(t *testing.T) {
	t.Parallel()
	noted, logic := &seen{}, newSlow()
	program := around(t, follows{seen: noted})
	address := open(t, program, component(t, program, logic.component))
	const call = `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-book"}}}`
	for _, text := range []string{"[" + call + "," + call + "]", " \n[" + call + "]", "[]"} {
		if said := post(t, address+"/mcp", inJSON, text); !strings.HasPrefix(said, "400 ") || !strings.Contains(said, "A message of MCP is one call, and no list of them.") {
			t.Errorf("%s: %s", text, said)
		}
		noted.expect(t, text, "/mcp invalid_argument")
	}
	if len(logic.begun) > 0 {
		t.Error("something was done")
	}
}

// asksLater asks its neighbour to change something: for the answer, or in a goroutine of its own when the answer is there.
type asksLater struct {
	booksv1.UnimplementedBooksServiceHandler

	there *connect.Client
	later chan struct{}
	asked chan error
}

func (a asksLater) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, a) }

func (a asksLater) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	copies := booksv1.NewCopiesServiceClient(a.there)
	if request.GetId() != "later" {
		_, err := copies.TakeCopy(ctx, wantedCopy(request.GetId()))
		return booksv1.GetBookResponse_builder{Book: aBook()}.Build(), err
	}
	go func() {
		<-a.later
		_, err := copies.TakeCopy(context.WithoutCancel(ctx), wantedCopy("a-book"))
		a.asked <- err
	}()
	return booksv1.GetBookResponse_builder{Book: aBook()}.Build(), nil
}

func aBook() *booksv1.Book {
	answer, _ := logic{}.GetBook(context.Background(), wanted("good"))
	return answer.GetBook()
}

// The work of a neighbour in the same program is a part of the call. Else whoever hangs up again and again would let
// begin as much of it as they like.
func TestTheWorkOfANeighbourHoldsThePlaceOfTheCall(t *testing.T) {
	t.Parallel()
	logic, program := newSlow(), library(t, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
	asks := asksLater{there: program.Nearby(component(t, program, logic.component)), later: make(chan struct{}), asked: make(chan error)}
	for protocol, client := range everyProtocol(t, open(t, program, component(t, program, asks.component))) {
		isOver := func(when string) {
			t.Helper()
			ctx, leave := context.WithCancel(t.Context())
			done := make(chan error, 1)
			go func() { done <- asked(ctx, client, getBook, "deaf") }()
			one := soon(t, "the work of the neighbour", logic.begun)
			leave()
			_ = soon(t, "the end of the call", done)
			for range 3 {
				if err := asked(t.Context(), client, getBook, "a-book"); connect.CodeOf(err) != connect.CodeUnavailable {
					t.Errorf("%s, %s: its place is free: %v", protocol, when, err)
				}
			}
			logic.goes <- struct{}{}
			_ = soon(t, "the end of the work", one.ended)
			if err := again(func() error { return asked(t.Context(), client, getBook, "later") }); err != nil {
				t.Errorf("%s, %s: its place is not free again: %v", protocol, when, err)
			}
		}
		isOver("first")
		// What a call leaves behind is no part of it, and gives no place back that is none.
		asks.later <- struct{}{}
		if err := soon(t, "the end of what goes on", asks.asked); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
		_ = soon(t, "its work", logic.begun)
		isOver("afterwards")
		asks.later <- struct{}{}
		_ = soon(t, "the end of what goes on", asks.asked)
		_ = soon(t, "its work", logic.begun)
	}
}
