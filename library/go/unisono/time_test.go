package unisono_test

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"runtime"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/types/known/structpb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// How long a call may take, and what becomes of its work when nobody waits for it any more.

// slow does what the number of the book says, for a read and for a change.
type slow struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler

	begun chan *work
	// goes lets the work go on that does not look at its context.
	goes chan struct{}
}

// A work is what the logic knows of its call.
type work struct {
	ctx   context.Context //nolint:containedctx // The test looks at it from outside of the call.
	until time.Time
	// ended gets how it has ended, nil when it is done.
	ended chan error
}

func newSlow() slow { return slow{begun: make(chan *work, 100), goes: make(chan struct{})} }

func (s slow) component(server *connect.Server) {
	booksv1.RegisterBooksServiceHandler(server, s)
	booksv1.RegisterCopiesServiceHandler(server, s)
}

func (s slow) works(ctx context.Context, id string) (*booksv1.Book, error) {
	until, _ := ctx.Deadline()
	one := &work{ctx: ctx, until: until, ended: make(chan error, 1)}
	s.begun <- one
	var err error
	switch id {
	case "a-while":
		select {
		case <-time.After(200 * time.Millisecond):
		case <-ctx.Done():
			err = ctx.Err()
		}
	case "for-ever":
		<-ctx.Done()
		err = ctx.Err()
	case "until-nobody-waits":
		<-unisono.HungUp(ctx)
	case "deaf":
		<-s.goes
	case "stamped":
		info, _ := connect.CallInfoForServerContext(ctx)
		if info.ReceiveStats.Size == 0 {
			err = errors.New("the logic does not know how long its call is")
		}
		info.ResponseHeader().Set("Shelf", "3")
		info.ResponseTrailer().Set("Room", "7")
	case "exits":
		one.ended <- nil
		runtime.Goexit()
	}
	one.ended <- err
	answer, _ := logic{}.GetBook(ctx, wanted(id))
	return answer.GetBook(), err
}

func (s slow) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	book, err := s.works(ctx, request.GetId())
	return booksv1.GetBookResponse_builder{Book: book}.Build(), err
}

func (s slow) FindBooks(ctx context.Context, request *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	book, err := s.works(ctx, request.GetTitle())
	return booksv1.FindBooksResponse_builder{Books: []*booksv1.Book{book}}.Build(), err
}

func (s slow) TakeCopy(ctx context.Context, request *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	book, err := s.works(ctx, request.GetId())
	return booksv1.TakeCopyResponse_builder{Book: book}.Build(), err
}

// asked calls the read or the change with this number, and gives its error.
func asked(ctx context.Context, client *connect.Client, path, id string) (err error) {
	if path == takeCopy {
		_, err = booksv1.NewCopiesServiceClient(client).TakeCopy(ctx, wantedCopy(id))
	} else {
		_, err = booksv1.NewBooksServiceClient(client).GetBook(ctx, wanted(id))
	}
	return err
}

// soon gives what comes, and ends the test when nothing does.
func soon[What any](t *testing.T, what string, from <-chan What) What {
	t.Helper()
	select {
	case came := <-from:
		return came
	case <-time.After(5 * time.Second):
		t.Fatalf("%s does not come", what)
		panic("unreachable")
	}
}

// again asks until there is no error any more, and gives the last one when there always is.
func again(asks func() error) (err error) {
	for end := time.Now().Add(5 * time.Second); time.Now().Before(end); time.Sleep(10 * time.Millisecond) {
		if err = asks(); err == nil {
			return nil
		}
	}
	return err
}

// patience is how long a caller waits whose call has to begin.
const patience = 300 * time.Millisecond

// patiently does this with patience, and with twice as much each time that the work has not begun before it was over: a
// busy machine needs longer for that.
func patiently(t *testing.T, does func(waits time.Duration) (hasBegun bool)) {
	t.Helper()
	for waits := patience; waits < time.Minute; waits *= 2 {
		if does(waits) {
			return
		}
	}
	t.Error("the work never begins in time")
}

// ofIt is the work of a call that is over, or nil when it has not begun.
func (s slow) ofIt() *work {
	select {
	case one := <-s.begun:
		return one
	case <-time.After(time.Second):
		return nil
	}
}

// isAbout holds a time against what is expected. A busy machine is late, and never early.
func isAbout(t *testing.T, what string, took, expected time.Duration) {
	t.Helper()
	if took < expected-30*time.Millisecond || took > expected+5*time.Second {
		t.Errorf("%s: %s, and %s is expected", what, took, expected)
	}
}

// slowly makes a program with these options and the slow logic, open to all.
func slowly(t *testing.T, options ...unisono.Option) (slow, *unisono.Program, *unisono.Component, map[string]*connect.Client) {
	t.Helper()
	logic, program := newSlow(), library(t, options...)
	there := component(t, program, logic.component)
	return logic, program, there, everyProtocol(t, open(t, program, there))
}

func TestTheProgramSaysHowLongACallMayTake(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		usually, atMost time.Duration
		options         []unisono.Option
	}{
		{30 * time.Second, time.Minute, nil},
		{10 * time.Second, 25 * time.Second, []unisono.Option{unisono.WithTimeForACall(10*time.Second, 25*time.Second)}},
		{90 * time.Second, 200 * time.Second, []unisono.Option{unisono.WithTimeForACall(90*time.Second, 200*time.Second)}},
	} {
		logic, program, there, clients := slowly(t, one.options...)
		for protocol, client := range clients {
			for _, call := range []struct {
				path            string
				waits, expected time.Duration
			}{
				{getBook, 0, one.usually},
				{getBook, time.Hour, one.atMost},
				{takeCopy, 0, one.usually},
				{takeCopy, time.Second, one.usually},
				{takeCopy, time.Hour, one.atMost},
			} {
				ctx, end := t.Context(), func() {}
				if call.waits > 0 {
					ctx, end = context.WithTimeout(ctx, call.waits)
				}
				begun := time.Now()
				err := asked(ctx, client, call.path, "a-book")
				end()
				if err != nil {
					t.Fatalf("%s, %s: %v", protocol, call.path, err)
				}
				isAbout(t, fmt.Sprintf("%s, %s, waits %s", protocol, call.path, call.waits), (<-logic.begun).until.Sub(begun), call.expected)
			}
		}
		// A neighbour has what its caller has, and here nobody has said anything, or too much.
		for _, path := range []string{getBook, takeCopy} {
			long, end := context.WithTimeout(t.Context(), time.Hour)
			for _, ctx := range []context.Context{t.Context(), long} {
				begun := time.Now()
				if err := asked(ctx, program.Nearby(there), path, "a-book"); err != nil {
					t.Fatal(err)
				}
				isAbout(t, "memory, "+path, (<-logic.begun).until.Sub(begun), one.atMost)
			}
			end()
		}
	}
}

func TestWorkThatLooksAtItsContextIsBrokenOffInTime(t *testing.T) {
	t.Parallel()
	patiently(t, func(usually time.Duration) bool {
		atMost := usually + 200*time.Millisecond
		logic, program, there, clients := slowly(t, unisono.WithTimeForACall(usually, atMost))
		clients["memory"] = program.Nearby(there)
		for protocol, client := range clients {
			for _, path := range []string{getBook, takeCopy} {
				begun, expected := time.Now(), usually
				if protocol == "memory" {
					expected = atMost
				}
				if err := asked(t.Context(), client, path, "for-ever"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
					t.Errorf("%s, %s: %v", protocol, path, err)
				}
				isAbout(t, protocol+", "+path, time.Since(begun), expected)
				one := logic.ofIt()
				if one == nil {
					return false
				}
				if err := soon(t, "the end", one.ended); !errors.Is(err, context.DeadlineExceeded) {
					t.Errorf("%s, %s: the work ends with %v", protocol, path, err)
				}
			}
		}
		return true
	})
}

// Whoever waits for less hears sooner that it takes too long, and that is all.
func TestNoCallerMakesTheTimeOfAChangeShorter(t *testing.T) {
	t.Parallel()
	logic, program, there, clients := slowly(t)
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		patiently(t, func(waits time.Duration) bool {
			ctx, end := context.WithTimeout(t.Context(), waits)
			defer end()
			if err := asked(ctx, client, takeCopy, "deaf"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
				t.Errorf("%s: %v", protocol, err)
			}
			one := logic.ofIt()
			if one == nil {
				return false
			}
			if err := one.ctx.Err(); err != nil {
				t.Errorf("%s: the work has to end too: %v", protocol, err)
			}
			logic.goes <- struct{}{}
			_ = soon(t, "the end", one.ended)
			return true
		})
	}
}

// Connect has it so, and MCP has no word for it.
func TestACallWithoutAnyTimeDoesNotBegin(t *testing.T) {
	t.Parallel()
	logic, program := newSlow(), library(t)
	address := open(t, program, component(t, program, logic.component))
	call := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-book"}}}`
	for path, text := range map[string]string{takeCopy: `{"id":"a-book"}`, "/mcp": call} {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+path, strings.NewReader(text))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/json")
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Connect-Timeout-Ms", "0")
		if said := answerTo(t, request); !strings.HasPrefix(said, "504 ") || !strings.Contains(said, "deadline_exceeded") {
			t.Errorf("%s: %s", path, said)
		}
	}
	time.Sleep(50 * time.Millisecond)
	if len(logic.begun) > 0 {
		t.Error("the work has begun")
	}
}

// asksSlowly works for a while and asks its neighbour then, to read or to change something.
type asksSlowly struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler

	there *connect.Client
	// works is how long it works before.
	works time.Duration
	// waits is how long it gives the neighbour, when it says so.
	waits time.Duration
}

func (a asksSlowly) component(server *connect.Server) {
	booksv1.RegisterBooksServiceHandler(server, a)
	booksv1.RegisterCopiesServiceHandler(server, a)
}

func (a asksSlowly) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	time.Sleep(a.works)
	if a.waits > 0 {
		limited, end := context.WithTimeout(ctx, a.waits)
		defer end()
		ctx = limited
	}
	return booksv1.NewBooksServiceClient(a.there).GetBook(ctx, request)
}

func (a asksSlowly) TakeCopy(ctx context.Context, request *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	read, err := a.GetBook(ctx, wanted(request.GetId()))
	return booksv1.TakeCopyResponse_builder{Book: read.GetBook()}.Build(), err
}

// Three calls, each of which needs the next.
func TestAChainOfCallsEndsInTheTimeOfTheFirst(t *testing.T) {
	t.Parallel()
	// So long that a busy machine is not taken for one of them.
	const works = 2 * time.Second
	program := library(t)
	for _, way := range []string{"through memory", "over Connect", "over gRPC", "over MCP"} {
		t.Run(way, func(t *testing.T) {
			t.Parallel()
			last := newSlow()
			third := everyWay(t, program, component(t, program, last.component))[way]
			second := everyWay(t, program, component(t, program, asksSlowly{there: third, works: works}.component))[way]
			first := everyWay(t, program, component(t, program, asksSlowly{there: second, works: works}.component))[way]
			begun := time.Now()
			ctx, end := context.WithTimeout(t.Context(), 20*time.Second)
			if err := asked(ctx, first, getBook, "a-book"); err != nil {
				t.Fatal(err)
			}
			end()
			// Anew at each step it would have twice as much more.
			if until := (<-last.begun).until.Sub(begun); until > 20*time.Second+works || until < 19*time.Second {
				t.Errorf("the last one has time until %s", until)
			}
			patiently(t, func(waits time.Duration) bool {
				ctx, end := context.WithTimeout(t.Context(), 2*works+waits)
				defer end()
				if err := asked(ctx, first, getBook, "for-ever"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
					t.Error(err)
				}
				over, one := time.Now(), last.ofIt()
				if one == nil {
					return false
				}
				_ = soon(t, "the end", one.ended)
				if took := time.Since(over); took > works {
					t.Errorf("the last work goes on for %s", took)
				}
				return true
			})
		})
	}
}

// Its work goes on when its caller has gone, and no neighbour is left with the little time that they had.
func TestAChangeGivesItsNeighbourTheTimeOfItsOwnWork(t *testing.T) {
	t.Parallel()
	last, program := newSlow(), library(t)
	for way, there := range everyWay(t, program, component(t, program, last.component)) {
		first := program.Nearby(component(t, program, asksSlowly{there: there}.component))
		patiently(t, func(waits time.Duration) bool {
			ctx, end := context.WithTimeout(t.Context(), waits)
			defer end()
			begun := time.Now()
			if err := asked(ctx, first, takeCopy, "deaf"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
				t.Errorf("%s: %v", way, err)
			}
			one := last.ofIt()
			if one == nil {
				return false
			}
			isAbout(t, way, one.until.Sub(begun), 30*time.Second)
			if err := one.ctx.Err(); err != nil {
				t.Errorf("%s: the neighbour has to end too: %v", way, err)
			}
			last.goes <- struct{}{}
			_ = soon(t, "the end", one.ended)
			return true
		})
	}
}

func TestWhoeverAsksANeighbourMayWaitForLess(t *testing.T) {
	t.Parallel()
	last, program := newSlow(), library(t)
	for way, there := range everyWay(t, program, component(t, program, last.component)) {
		for waits, expected := range map[time.Duration]time.Duration{10 * time.Second: 10 * time.Second, time.Hour: 20 * time.Second} {
			first := program.Nearby(component(t, program, asksSlowly{there: there, waits: waits}.component))
			ctx, end := context.WithTimeout(t.Context(), 20*time.Second)
			begun := time.Now()
			if err := asked(ctx, first, getBook, "a-book"); err != nil {
				t.Fatalf("%s: %v", way, err)
			}
			end()
			isAbout(t, fmt.Sprintf("%s, a neighbour of one that waits for %s", way, waits), (<-last.begun).until.Sub(begun), expected)
		}
	}
}

// fallsSilent takes every connection and gives each this much of an answer, and then nothing.
func fallsSilent(t *testing.T, part string) (address string) {
	t.Helper()
	listener, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = listener.Close() })
	go func() {
		for {
			call, err := listener.Accept()
			if err != nil {
				return
			}
			go func() {
				defer func() { _ = call.Close() }()
				_, _ = call.Read(make([]byte, 4096))
				_, _ = io.WriteString(call, part)
				_, _ = io.Copy(io.Discard, call)
			}()
		}
	}()
	return "http://" + listener.Addr().String()
}

// No other call ends together with it, and nobody else would end it.
func TestACallFromOutsideOfAnyCallEndsWhenItsNeighbourFallsSilent(t *testing.T) {
	t.Parallel()
	const atMost = 300 * time.Millisecond
	const inProto = "HTTP/1.1 200 OK\r\nContent-Type: application/proto\r\nContent-Length: 9\r\n\r\n<"
	const inEvents = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {"
	noted := &seen{}
	program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{follows{seen: noted}}, all...),
		unisono.WithTimeForACall(100*time.Millisecond, atMost))
	if err != nil {
		t.Fatal(err)
	}
	for _, one := range []struct {
		part        string
		ways        []unisono.Way
		waits, ends time.Duration
	}{
		{"", nil, 0, atMost},
		{inProto, nil, 0, atMost},
		{"", []unisono.Way{unisono.OverMCP("/mcp")}, 0, atMost},
		{inEvents, []unisono.Way{unisono.OverMCP("/mcp")}, 0, atMost},
		// The one who calls says another time.
		{inProto, nil, 100 * time.Millisecond, 100 * time.Millisecond},
		{inProto, nil, 600 * time.Millisecond, 600 * time.Millisecond},
	} {
		there, err := program.At(fallsSilent(t, one.part), one.ways...)
		if err != nil {
			t.Fatal(err)
		}
		ctx, end := t.Context(), func() {}
		if one.waits > 0 {
			ctx, end = context.WithTimeout(ctx, one.waits)
		}
		begun, which := time.Now(), fmt.Sprintf("%q, %d, %s", one.part, len(one.ways), one.waits)
		if err := asked(ctx, there, getBook, "a-book"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
			t.Errorf("%s: %v", which, err)
		}
		isAbout(t, which, time.Since(begun), one.ends)
		end()
		noted.expect(t, which, "there "+getBook+" stopped deadline_exceeded")
	}
	// What an extension adds to a call may not come either.
	never, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{passes{in: "Send", waits: true}}, all...),
		unisono.WithTimeForACall(100*time.Millisecond, atMost))
	if err != nil {
		t.Fatal(err)
	}
	begun := time.Now()
	if err := asked(t.Context(), never.Nearby(component(t, never, logic{}.books)), getBook, "good"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
		t.Error(err)
	}
	isAbout(t, "an extension", time.Since(begun), atMost)
}

// beginsToSend comes to the program with the head of a call and a part of its message.
func beginsToSend(t *testing.T, address, verb, path, form string) net.Conn {
	t.Helper()
	return connects(t, address, fmt.Sprintf("%s %s HTTP/1.1\r\nHost: library.test\r\nContent-Type: %s\r\nContent-Length: 1000\r\n\r\n{", verb, path, form))
}

// connects comes to the program and says this.
func connects(t *testing.T, address, says string) net.Conn {
	t.Helper()
	at, err := url.Parse(address)
	if err != nil {
		t.Fatal(err)
	}
	call, err := (&net.Dialer{}).DialContext(t.Context(), "tcp", at.Host)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = call.Close() })
	if _, err := io.WriteString(call, says); err != nil {
		t.Fatal(err)
	}
	return call
}

// all of an answer, up to the end of the connection.
func allOf(t *testing.T, call net.Conn) string {
	t.Helper()
	if err := call.SetReadDeadline(time.Now().Add(5 * time.Second)); err != nil {
		t.Fatal(err)
	}
	said, err := io.ReadAll(call)
	if err != nil {
		t.Errorf("after %q: %v", said, err)
	}
	return string(said)
}

// Nobody holds a connection for longer than a call may take by sending slowly.
func TestACallThatNeverArrivesIsLetGo(t *testing.T) {
	t.Parallel()
	const usually = 300 * time.Millisecond
	noted := &seen{}
	program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{follows{seen: noted}}, all...),
		unisono.WithTimeForACall(usually, time.Second))
	if err != nil {
		t.Fatal(err)
	}
	address := open(t, program, component(t, program, logic{}.books))
	for _, one := range []struct{ path, form, says string }{
		{getBook, "application/json", "HTTP/1.1 504 "},
		{getBook, "application/proto", "HTTP/1.1 504 "},
		{"/mcp", "application/json", "HTTP/1.1 504 "},
		{getBook, "application/grpc-web+proto", "HTTP/1.1 200 "},
	} {
		begun, call := time.Now(), beginsToSend(t, address, http.MethodPost, one.path, one.form)
		said := allOf(t, call)
		isAbout(t, one.path+", "+one.form, time.Since(begun), usually)
		if !strings.HasPrefix(said, one.says) || !strings.Contains(said, "The call took too long to arrive.") {
			t.Errorf("%s, %s: %s", one.path, one.form, said)
		}
		noted.expect(t, one.path, one.path+" stopped deadline_exceeded")
	}
	// One with GET has everything in its address, and says that more comes.
	const inAddress = getBook + "?connect=v1&encoding=json&message=%7B%22id%22%3A%22good%22%7D"
	begun, call := time.Now(), connects(t, address, "GET "+inAddress+" HTTP/1.1\r\nHost: library.test\r\nTransfer-Encoding: chunked\r\n\r\n")
	if said := allOf(t, call); !strings.HasPrefix(said, "HTTP/1.1 504 ") {
		t.Errorf("with GET: %s", said)
	}
	isAbout(t, "with GET", time.Since(begun), usually)
	noted.expect(t, "with GET", getBook+" stopped deadline_exceeded")
	// Over HTTP/2 there may be other calls on the connection, and that one stays.
	protocols := &http.Protocols{}
	protocols.SetUnencryptedHTTP2(true)
	newer := &http.Client{Transport: &http.Transport{Protocols: protocols}}
	for _, form := range []string{"application/json", "application/grpc"} {
		rest, sends := io.Pipe()
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+getBook, rest)
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", form)
		go func() { _, _ = io.WriteString(sends, "\x00") }()
		begun := time.Now()
		answer, err := newer.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		_, _ = io.Copy(io.Discard, answer.Body)
		_ = answer.Body.Close()
		isAbout(t, form, time.Since(begun), usually)
		if form == "application/json" && answer.StatusCode != http.StatusGatewayTimeout || form != "application/json" && answer.Header.Get("Grpc-Status")+answer.Trailer.Get("Grpc-Status") != "4" {
			t.Errorf("%s: %d %v %v", form, answer.StatusCode, answer.Header, answer.Trailer)
		}
		noted.expect(t, form, getBook+" stopped deadline_exceeded")
	}
}

// overtaken is the context of a call whose connection net/http has ended when its time was over, a moment before the
// context itself has heard of the time: so it goes on a busy machine.
type overtaken struct {
	context.Context //nolint:containedctx // It is one.

	until time.Time
	gone  chan struct{}
}

func (o overtaken) Deadline() (time.Time, bool) { return o.until, true }
func (o overtaken) Done() <-chan struct{}       { return o.gone }

func (o overtaken) Err() error {
	select {
	case <-o.gone:
		return context.Canceled
	default:
		return nil
	}
}

// Whoever calls and still listens would take the one for an end that somebody wanted.
func TestATimeThatIsOverIsToldAsThatWhoeverHearsOfItFirst(t *testing.T) {
	t.Parallel()
	for name, one := range map[string]struct {
		id     string
		others int
	}{
		"at work":           {id: "for-ever"},
		"work that is deaf": {id: "deaf"},
		"before a place":    {id: "a-book", others: 1},
	} {
		logic, _, routes := slowRoutes(t, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(time.Minute))
		asks := func(ctx context.Context, id string) *httptest.ResponseRecorder {
			said := httptest.NewRecorder()
			request := httptest.NewRequestWithContext(ctx, http.MethodPost, getBook, strings.NewReader(fmt.Sprintf(`{"id": %q}`, id)))
			request.Header.Set("Content-Type", inJSON)
			routes.ServeHTTP(said, request)
			return said
		}
		for range one.others {
			go asks(t.Context(), "deaf")
			_ = soon(t, "the other call", logic.begun)
		}
		call := overtaken{Context: t.Context(), until: time.Now().Add(patience), gone: make(chan struct{})}
		time.AfterFunc(patience, func() { close(call.gone) })
		if said := asks(call, one.id); said.Code != http.StatusGatewayTimeout || !strings.Contains(said.Body.String(), "deadline_exceeded") {
			t.Errorf("%s: %d %s", name, said.Code, said.Body)
		}
		close(logic.goes)
	}
}

// The timer of a context comes late on a busy machine. By then work would have begun of which nobody hears any more.
func TestNothingIsDoneWhenTheTimeIsOverAndTheContextDoesNotKnow(t *testing.T) {
	t.Parallel()
	noted, logic := &seen{}, newSlow()
	program := around(t, follows{seen: noted})
	routes, err := program.Open(component(t, program, logic.component))
	if err != nil {
		t.Fatal(err)
	}
	for path, text := range map[string]string{
		getBook: `{"id": "a-book"}`, takeCopy: `{"id": "a-book"}`,
		"/mcp": `{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "GetBook", "arguments": {"id": "a-book"}}}`,
	} {
		said, late := httptest.NewRecorder(), overtaken{Context: t.Context(), until: time.Now(), gone: make(chan struct{})}
		request := httptest.NewRequestWithContext(late, http.MethodPost, path, strings.NewReader(text))
		request.Header.Set("Content-Type", inJSON)
		request.Header.Set("Accept", "application/json, text/event-stream")
		routes.ServeHTTP(said, request)
		if said.Code != http.StatusGatewayTimeout || !strings.Contains(said.Body.String(), "Nothing was done.") {
			t.Errorf("%s: %d %s", path, said.Code, said.Body)
		}
		noted.expect(t, path, path+" stopped deadline_exceeded")
	}
	if len(logic.begun) > 0 {
		t.Error("something was done")
	}
}

// hangsUp lets a call begin, leaves it, and tells how its work has ended.
func hangsUp(t *testing.T, logic slow, client *connect.Client, path, id string) error {
	t.Helper()
	ctx, leave := context.WithCancel(t.Context())
	done := make(chan error, 1)
	go func() { done <- asked(ctx, client, path, id) }()
	one := soon(t, "the work", logic.begun)
	leave()
	if err := soon(t, "the end of the call", done); connect.CodeOf(err) != connect.CodeCanceled {
		t.Errorf("%s, %s: %v", path, id, err)
	}
	return soon(t, "the end of the work", one.ended)
}

// Otherwise the data would stay as they were when the connection broke.
func TestAChangeIsFinishedAndAReadStopsWhenItsCallerHangsUp(t *testing.T) {
	t.Parallel()
	logic, program, there, clients := slowly(t)
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		if err := hangsUp(t, logic, client, takeCopy, "a-while"); err != nil {
			t.Errorf("%s: a change ends with %v", protocol, err)
		}
		if err := hangsUp(t, logic, client, getBook, "for-ever"); !errors.Is(err, context.Canceled) {
			t.Errorf("%s: a read ends with %v", protocol, err)
		}
	}
}

func TestTheLogicLearnsThatNobodyWaitsAnyMore(t *testing.T) {
	t.Parallel()
	logic, program, there, clients := slowly(t)
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		for _, path := range []string{getBook, takeCopy} {
			if err := hangsUp(t, logic, client, path, "until-nobody-waits"); err != nil {
				t.Errorf("%s, %s: %v", protocol, path, err)
			}
		}
		// It is so for whoever waits no longer too. The answer may still reach them in the last moment.
		patiently(t, func(waits time.Duration) bool {
			ctx, end := context.WithTimeout(t.Context(), waits)
			defer end()
			_ = asked(ctx, client, takeCopy, "until-nobody-waits")
			one := logic.ofIt()
			if one == nil {
				return false
			}
			_ = soon(t, "the end of the work", one.ended)
			if err := one.ctx.Err(); err != nil && !errors.Is(err, context.Canceled) {
				t.Errorf("%s: the time of the change is over: %v", protocol, err)
			}
			return true
		})
	}
	if unisono.HungUp(context.Background()) != nil {
		t.Error("nobody can hang up where nobody has called")
	}
}

// In the versions of MCP before 2026-07-28 a broken connection does not mean it.
func TestAnOlderAgentWhoseConnectionBreaksHasNotHungUp(t *testing.T) {
	t.Parallel()
	logic, program := newSlow(), library(t)
	address := open(t, program, component(t, program, logic.component))
	for _, version := range []string{"2025-03-26", "2025-06-18", "2025-11-25"} {
		ctx, leave := context.WithCancel(t.Context())
		request, err := http.NewRequestWithContext(ctx, http.MethodPost, address+"/mcp", strings.NewReader(
			`{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-while"}}}`))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/json")
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Mcp-Protocol-Version", version)
		done := make(chan error, 1)
		go func() {
			answer, err := http.DefaultClient.Do(request)
			if err == nil {
				err = answer.Body.Close()
			}
			done <- err
		}()
		one := soon(t, "the work", logic.begun)
		leave()
		if err := soon(t, "the end of the call", done); !errors.Is(err, context.Canceled) {
			t.Errorf("%s: %v", version, err)
		}
		if err := soon(t, "the end of the work", one.ended); err != nil {
			t.Errorf("%s: %v", version, err)
		}
	}
}

// Go stops no goroutine, so nobody waits for one that does not stop by itself.
func TestWhoeverCallsHearsInTimeOfWorkThatDoesNotLookAtItsContext(t *testing.T) {
	t.Parallel()
	patiently(t, func(usually time.Duration) bool {
		logic, program, there, clients := slowly(t, unisono.WithTimeForACall(usually, usually), unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
		for protocol, client := range clients {
			for _, path := range []string{getBook, takeCopy} {
				if !isDeaf(t, logic, client, protocol, path, usually) {
					return false
				}
			}
		}
		// A neighbour that does not stop holds up nobody either.
		if err := asked(t.Context(), program.Nearby(there), getBook, "deaf"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
			t.Errorf("memory: %v", err)
		}
		if logic.ofIt() == nil {
			return false
		}
		logic.goes <- struct{}{}
		return true
	})
}

// isDeaf asks for work that does not look at its context, and lets it go. It tells whether the work has begun in time.
func isDeaf(t *testing.T, logic slow, client *connect.Client, protocol, path string, usually time.Duration) bool {
	t.Helper()
	lines := func() int {
		return len(logged.lines(t, map[string]string{
			"level": "WARN", "part": "unisono/work", "method": path, "msg": "the work of a call goes on after its time, and keeps its place",
		}))
	}
	before, begun := lines(), time.Now()
	if err := asked(t.Context(), client, path, "deaf"); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
		t.Errorf("%s, %s: %v", protocol, path, err)
	}
	isAbout(t, protocol+", "+path, time.Since(begun), usually)
	one := logic.ofIt()
	if one == nil {
		return false
	}
	// It takes memory for as long as it goes on, and the next call would take more.
	next := connect.CodeOf(asked(t.Context(), client, path, "a-book"))
	if next != connect.CodeUnavailable && next != connect.CodeDeadlineExceeded {
		t.Errorf("%s, %s: its place is free: %v", protocol, path, next)
	}
	if path == takeCopy && (protocol == "Connect" || protocol == "MCP") {
		if err := again(func() error {
			if more := lines() - before; more != 1 {
				return fmt.Errorf("the log has %d lines of it", more)
			}
			return nil
		}); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
	}
	logic.goes <- struct{}{}
	_ = soon(t, "the end", one.ended)
	if err := again(func() error { return asked(t.Context(), client, path, "a-book") }); err != nil {
		t.Errorf("%s, %s: its place is not free again: %v", protocol, path, err)
	}
	// The answer to one of them may have come too late.
	for len(logic.begun) > 0 {
		<-logic.begun
	}
	return next == connect.CodeUnavailable
}

// deaf says what an agent gets to see only when it is let go.
type deaf struct {
	unisono.BaseExtension

	asked, goes chan struct{}
}

func (d deaf) VisibleInMCP(_ context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
	d.asked <- struct{}{}
	<-d.goes
	return methods, nil
}

func TestWhoeverCallsHearsInTimeOfAnExtensionThatDoesNotLookAtItsContext(t *testing.T) {
	t.Parallel()
	patiently(t, func(usually time.Duration) bool {
		asked, goes := make(chan struct{}, 100), make(chan struct{})
		program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{deaf{asked: asked, goes: goes}}, all...),
			unisono.WithTimeForACall(usually, usually), unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
		if err != nil {
			t.Fatal(err)
		}
		address := open(t, program, component(t, program, logic{}.books))
		begun := time.Now()
		if said := post(t, address+"/mcp", inJSON, listTools); !strings.HasPrefix(said, "504 ") || !strings.Contains(said, "deadline_exceeded") {
			t.Error(said)
		}
		isAbout(t, "the list", time.Since(begun), usually)
		hasBegun := len(asked) > 0
		next := post(t, address+"/mcp", inJSON, listTools)
		if hasBegun && !strings.HasPrefix(next, "503 ") && !strings.HasPrefix(next, "504 ") {
			t.Errorf("its place is free: %s", next)
		}
		close(goes)
		if err := again(func() error {
			if said := post(t, address+"/mcp", inJSON, listTools); !strings.HasPrefix(said, "200 ") {
				return errors.New(said)
			}
			return nil
		}); err != nil {
			t.Errorf("its place is not free again: %v", err)
		}
		// The time of the next one may have been over before anybody looked for a place.
		return hasBegun && strings.HasPrefix(next, "503 ")
	})
}

// What an extension had to say of the call goes out though its work has not ended, and what the logic says with its
// answer goes with that.
func TestTheHeadersOfAnAnswerGoWithIt(t *testing.T) {
	t.Parallel()
	patiently(t, func(waits time.Duration) bool {
		program, err := unisono.NewProgram("library", "0.0.0", both, append([]unisono.Extension{stamps{}}, all...), unisono.WithTimeForACall(waits, waits))
		if err != nil {
			t.Fatal(err)
		}
		logic := newSlow()
		defer close(logic.goes)
		clients := everyProtocol(t, open(t, program, component(t, program, logic.component)))
		delete(clients, "MCP")
		for protocol, client := range clients {
			for id, expected := range map[string]connect.Code{"stamped": 0, "deaf": connect.CodeDeadlineExceeded} {
				ctx, info := connect.NewClientContext(t.Context())
				err := asked(ctx, client, getBook, id)
				if logic.ofIt() == nil || expected == 0 && connect.CodeOf(err) == connect.CodeDeadlineExceeded {
					return false
				}
				if (err == nil) != (expected == 0) || err != nil && connect.CodeOf(err) != expected {
					t.Errorf("%s, %s: %v", protocol, id, err)
				}
				if until := info.ResponseHeader().Get("Opened-Until"); until != "18:00" {
					t.Errorf("%s, %s: %q", protocol, id, until)
				}
				if of, after := info.ResponseHeader().Get("Shelf"), info.ResponseTrailer().Get("Room"); id == "stamped" && (of != "3" || after != "7") {
					t.Errorf("%s: %q, %q", protocol, of, after)
				}
			}
		}
		return true
	})
}

// A method that may be asked twice changes something too.
func TestAMethodThatMayBeAskedTwiceIsAChange(t *testing.T) {
	t.Parallel()
	begun, ended := make(chan context.Context, 1), make(chan error, 1)
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{notes()}, nil)
	if err != nil {
		t.Fatal(err)
	}
	address := open(t, program, component(t, program, func(server *connect.Server) {
		server.Register(connect.Method{Spec: keepSpec, Handler: func(ctx context.Context, _ connect.Spec, stream connect.ServerStream) error {
			begun <- ctx
			<-unisono.HungUp(ctx)
			time.Sleep(10 * time.Millisecond)
			ended <- ctx.Err()
			return stream.Send(&structpb.Struct{})
		}})
	}))
	ctx, leave := context.WithCancel(t.Context())
	go func() { _, _ = keep(ctx, everyProtocol(t, address)["Connect"], &structpb.Struct{}) }()
	_ = soon(t, "the work", begun)
	leave()
	if err := soon(t, "the end", ended); err != nil {
		t.Error(err)
	}
}

// A test that fails in the logic does it, and whoever calls would wait for ever.
func TestLogicThatEndsItsGoroutineBreaksItsCallAlone(t *testing.T) {
	t.Parallel()
	_, program, there, clients := slowly(t, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0))
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		for _, path := range []string{getBook, takeCopy} {
			for id, code := range map[string]connect.Code{"exits": connect.CodeInternal, "a-book": 0} {
				if err := asked(t.Context(), client, path, id); (err == nil) != (code == 0) || err != nil && connect.CodeOf(err) != code {
					t.Errorf("%s, %s, %s: %v", protocol, path, id, err)
				}
			}
		}
	}
}

// Whoever follows a change hears how its work has ended, and that may be long after its caller has gone.
func TestTheEndOfAChangeIsToldWhenItHasEnded(t *testing.T) {
	t.Parallel()
	noted, logic := &seen{}, newSlow()
	program := around(t, follows{seen: noted})
	there := component(t, program, logic.component)
	for protocol, client := range everyProtocol(t, open(t, program, there)) {
		patiently(t, func(waits time.Duration) bool {
			ctx, end := context.WithTimeout(t.Context(), waits)
			defer end()
			_ = asked(ctx, client, takeCopy, "deaf")
			hasBegun := logic.ofIt() != nil
			// That of the message, in which the call was a step, has come.
			messages := 0
			if protocol == "MCP" {
				messages = 1
			}
			message := noted.all(t, messages)
			if !hasBegun {
				return false
			}
			if len(message) != messages {
				t.Errorf("%s: %q before the end", protocol, message)
			}
			logic.goes <- struct{}{}
			noted.expect(t, protocol, takeCopy+" ok")
			return true
		})
	}
}

func TestAProgramDoesNotTakeTimesThatAreNone(t *testing.T) {
	t.Parallel()
	const order = "WithTimeForACall takes first the time for a call whose caller names none, and then the longest that any may take, and these are "
	for _, one := range []struct {
		option unisono.Option
		says   string
	}{
		{unisono.WithTimeForACall(time.Minute, time.Second), order + "1m0s and 1s"},
		{unisono.WithTimeForACall(0, time.Second), order + "0s and 1s"},
		{unisono.WithTimeForACall(-time.Second, time.Second), order + "-1s and 1s"},
		{unisono.WithTimeToWait(-time.Second), "nobody can wait for a place for -1s"},
		{unisono.WithTimeToFinish(-time.Second), "no call can finish in -1s"},
		{unisono.WithTimeToRest(0), "a connection that rests for 0s cannot bring a call"},
		{unisono.WithCallsAtOnce(0), "a program that answers 0 calls at once answers none"},
		{unisono.WithCallsAtOnce(-1), "a program that answers -1 calls at once answers none"},
		{unisono.WithLargestMessage(-1), "the largest message cannot have less than no bytes"},
		{unisono.WithLargestMessageOverMCP(-1), "the largest message cannot have less than no bytes"},
	} {
		_, err := unisono.NewProgram("library", "0.0.0", both, all, one.option)
		refused(t, err, one.says)
	}
}

// For a change it would be easy to say how the work has ended, and not that nobody could read the answer.
func TestWhoeverFollowsHearsWhatTheCallerHears(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{notes()}, []unisono.Extension{follows{seen: noted}})
	if err != nil {
		t.Fatal(err)
	}
	address := open(t, program, component(t, program, func(server *connect.Server) {
		server.Register(connect.Method{Spec: keepSpec, Handler: func(_ context.Context, _ connect.Spec, stream connect.ServerStream) error {
			asked := &structpb.Struct{}
			if err := stream.Receive(asked); err != nil {
				return err
			}
			if len(asked.GetFields()) > 0 {
				return stream.Send(noteOf(structpb.NewStringValue(strings.Repeat("a", 32<<20))))
			}
			// JSON has no word for a value that is none.
			return stream.Send(noteOf(&structpb.Value{}))
		}})
	}))
	if said := post(t, address+keepSpec.Procedure, inJSON, "{}"); !strings.HasPrefix(said, "500 ") {
		t.Error(said)
	}
	noted.expect(t, "a change", keepSpec.Procedure+" internal")
	// The answer is on its way, so the work is done, and whoever writes that down does not ask whether it is read.
	const long = `{"long": true}`
	call := connects(t, address, fmt.Sprintf(
		"POST %s HTTP/1.1\r\nHost: library.test\r\nContent-Type: %s\r\nContent-Length: %d\r\n\r\n%s", keepSpec.Procedure, inJSON, len(long), long))
	if _, err := io.ReadFull(call, make([]byte, 1)); err != nil {
		t.Fatal(err)
	}
	_ = call.Close()
	noted.expect(t, "a change whose answer nobody takes", keepSpec.Procedure+" ok")
}

// Whichever of the two is first, somebody says how it has ended, and only once.
func TestAChangeThatEndsAsItsCallerGoesIsToldOnce(t *testing.T) {
	t.Parallel()
	const times = 500
	noted, gone := &seen{}, make(chan context.CancelFunc, 1)
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{notes()}, []unisono.Extension{follows{seen: noted}})
	if err != nil {
		t.Fatal(err)
	}
	client := program.Nearby(component(t, program, func(server *connect.Server) {
		server.Register(connect.Method{Spec: keepSpec, Handler: func(_ context.Context, _ connect.Spec, stream connect.ServerStream) error {
			(<-gone)()
			return stream.Send(&structpb.Struct{})
		}})
	}))
	for range times {
		ctx, leave := context.WithCancel(t.Context())
		gone <- leave
		_, _ = keep(ctx, client, &structpb.Struct{})
	}
	told := 0
	for _, step := range noted.all(t, 2*times) {
		if step == keepSpec.Procedure+" ok" {
			told++
		} else if strings.HasPrefix(step, keepSpec.Procedure) {
			t.Error(step)
		}
	}
	if told != times {
		t.Errorf("of %d changes %d were told", times, told)
	}
}
