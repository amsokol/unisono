package unisono_test

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// How a program bears the agents that hear events over a stream. What they hear is tested from outside; the logic here
// waits and counts as no component of the example does.

const (
	listReturned = "/library.books.v1.BooksService/ListReturnedBooks"
	traceOfAgent = "0af7651916cd43dd8448eb211c80319c"
)

// A door keeps those who come to it waiting while it is shut.
type door struct {
	mu   sync.Mutex
	shut chan struct{}
}

func (d *door) shuts() {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.shut = make(chan struct{})
}

func (d *door) opens() {
	d.mu.Lock()
	defer d.mu.Unlock()
	close(d.shut)
	d.shut = nil
}

func (d *door) passes(ctx context.Context) error {
	d.mu.Lock()
	shut := d.shut
	d.mu.Unlock()
	if shut == nil {
		return nil
	}
	select {
	case <-shut:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// returns are the books that have come back, as the copies of a program have them in one database.
type returns struct {
	booksv1.UnimplementedBooksServiceHandler

	mu    sync.Mutex
	books []*booksv1.ReturnedBook
	// chains has the chain of calls to which each question belongs.
	chains []string
	// asked is how many questions wait now, and atOnce how many at most.
	asked, atOnce int
	// Whoever asks what is new waits at one of them, and whoever wants a book at the other.
	asks, gets door
}

func (r *returns) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, r) }

func (r *returns) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	if err := r.gets.passes(ctx); err != nil {
		return nil, err
	}
	return logic{}.GetBook(ctx, request)
}

func (r *returns) bringBack() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	id := fmt.Sprintf("return-%d", len(r.books)+1)
	book, _ := logic{}.GetBook(context.Background(), wanted("a-book"))
	r.books = append(r.books, booksv1.ReturnedBook_builder{EventId: &id, HappenedAt: timestamppb.Now(), Book: book.GetBook()}.Build())
	return id
}

func (r *returns) ListReturnedBooks(ctx context.Context, request *booksv1.ListReturnedBooksRequest) (*booksv1.ListReturnedBooksResponse, error) {
	trace, _ := unisono.TraceOf(ctx)
	r.mu.Lock()
	r.chains = append(r.chains, trace.ID)
	r.mu.Unlock()
	// Whoever begins gets in at once.
	if request.HasAfter() {
		r.counts(1)
		defer r.counts(-1)
		if err := r.asks.passes(ctx); err != nil {
			return nil, err
		}
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	mark := strconv.Itoa(len(r.books))
	answer := booksv1.ListReturnedBooksResponse_builder{Mark: &mark}
	if request.HasAfter() {
		after, err := strconv.Atoi(request.GetAfter())
		if err != nil {
			return nil, err
		}
		answer.Events = slices.Clone(r.books[after:])
	}
	return answer.Build(), nil
}

func (r *returns) counts(more int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.asked += more
	r.atOnce = max(r.atOnce, r.asked)
}

func (r *returns) questions() (now, atOnce int, chains []string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.asked, r.atOnce, slices.Clone(r.chains)
}

// revokes refuses everybody when it is told to.
type revokes struct {
	unisono.BaseExtension

	areTaken *atomic.Bool
}

func (r revokes) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	if r.areTaken.Load() {
		return ctx, connect.NewError(connect.CodePermissionDenied, "Not any more.")
	}
	return ctx, nil
}

// returning serves a program whose books come back.
func returning(t *testing.T, books *returns, extensions []unisono.Extension, options ...unisono.Option) serving {
	t.Helper()
	program, routes := books.in(t, extensions, options...)
	return served(t, program, routes)
}

// in puts them into a program.
func (r *returns) in(t *testing.T, extensions []unisono.Extension, options ...unisono.Option) (*unisono.Program, *http.ServeMux) {
	t.Helper()
	program, err := unisono.NewProgram("library", "0.0.0", both, slices.Concat(extensions, []unisono.Extension{unisono.LogCalls()}, all), options...)
	if err != nil {
		t.Fatal(err)
	}
	routes, err := program.Open(component(t, program, r.component))
	if err != nil {
		t.Fatal(err)
	}
	return program, routes
}

// says sends a message of MCP.
func (s serving) says(t *testing.T, client *http.Client, method, params string) io.ReadCloser {
	t.Helper()
	text := `{"jsonrpc":"2.0","id":1,"method":"` + method + `","params":{` + params + `"_meta":{` +
		`"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},` +
		`"traceparent":"00-` + traceOfAgent + `-b7ad6b7169203331-01"}}}`
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, "http://library.test/mcp", strings.NewReader(text))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": inJSON, "Mcp-Protocol-Version": "2026-07-28", "Mcp-Method": method,
	} {
		request.Header.Set(name, value)
	}
	if params != "" {
		request.Header.Set("Mcp-Name", "book.returned")
	}
	response, err := client.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = response.Body.Close() })
	return response.Body
}

// An agent hears over a stream.
type agent struct {
	body io.ReadCloser
	from *bufio.Reader
}

// hearing opens a stream that goes on from this mark, or begins now when it is null.
func (s serving) hearing(t *testing.T, client *http.Client, cursor string) agent {
	t.Helper()
	body := s.says(t, client, "events/stream", `"name":"book.returned","cursor":`+cursor+`,`)
	one := agent{body, bufio.NewReader(body)}
	one.hears(t, "active")
	return one
}

type said struct {
	Method string
	Params struct {
		EventID string
		Error   struct {
			Code    int
			Message string
		}
	}
	Result struct{ ResultType string }
}

// next is the next message, and false at the end. In a test that waits for what never comes the time runs as fast as the
// machine.
func (a agent) next(t *testing.T) (one said, isOne bool) {
	t.Helper()
	tooLong := time.AfterFunc(10*time.Minute, func() { _ = a.body.Close() })
	defer tooLong.Stop()
	line, err := a.from.ReadString('\n')
	if errors.Is(err, io.EOF) && line == "" {
		return said{}, false
	}
	if err != nil {
		t.Fatalf("%q: %v", line, err)
	}
	if err := json.Unmarshal([]byte(strings.TrimPrefix(line, "data: ")), &one); err != nil {
		t.Fatalf("%q: %v", line, err)
	}
	if _, err := a.from.ReadString('\n'); err != nil {
		t.Fatal(err)
	}
	return one, true
}

func (a agent) hears(t *testing.T, what string) said {
	t.Helper()
	one, isOne := a.next(t)
	if !isOne || one.Method != "notifications/events/"+what {
		t.Fatalf("no %s, and %+v", what, one)
	}
	return one
}

// hearsOf looks whether the next event is this one. Until then it may hear that the stream is alive.
func (a agent) hearsOf(t *testing.T, id string) {
	t.Helper()
	for {
		one, isOne := a.next(t)
		if isOne && one.Method == "notifications/events/heartbeat" {
			continue
		}
		if !isOne || one.Params.EventID != id {
			t.Fatalf("instead of %s came %+v", id, one)
		}
		return
	}
}

func (a agent) hearsTheEnd(t *testing.T) {
	t.Helper()
	if one, _ := a.next(t); one.Result.ResultType != "complete" {
		t.Errorf("no last word: %+v", one)
	}
	if one, isOne := a.next(t); isOne {
		t.Errorf("after the end came %+v", one)
	}
}

func (s serving) givesABook(t *testing.T, client *http.Client) int {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, "http://library.test"+getBook, strings.NewReader(`{"id":"a-book"}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", inJSON)
	answer, err := client.Do(request)
	if err != nil {
		t.Error(err)
		return 0
	}
	_, _ = io.Copy(io.Discard, answer.Body)
	_ = answer.Body.Close()
	return answer.StatusCode
}

// Nor does it ask when the last place is taken: whoever calls waits for the answer, and the agent hears that the stream is
// alive.
func TestAStreamOfEventsTakesNoPlaceOfACall(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books := &returns{}
		one := returning(t, books, nil, unisono.WithCallsAtOnce(1), unisono.WithTimeToWait(0), unisono.WithEventStreams(3))
		client := one.client(t, nil)
		var agents []agent
		for range 3 {
			agents = append(agents, one.hearing(t, client, "null"))
		}
		if status := one.givesABook(t, client); status != http.StatusOK {
			t.Errorf("no place is left for a call: %d", status)
		}
		books.gets.shuts()
		called := make(chan int, 1)
		go func() { called <- one.givesABook(t, client) }()
		synctest.Wait()
		id := books.bringBack()
		_, _, before := books.questions()
		time.Sleep(20 * time.Second)
		if _, _, after := books.questions(); len(after) != len(before) {
			t.Errorf("it has asked %d times in the last place", len(after)-len(before))
		}
		books.gets.opens()
		if status := <-called; status != http.StatusOK {
			t.Errorf("the call: %d", status)
		}
		for _, agent := range agents {
			agent.hearsOf(t, id)
		}
	})
}

func TestTheQuestionsOfAllStreamsTakeAQuarterOfThePlaces(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books := &returns{}
		// The order of the options is the program's own.
		one := returning(t, books, nil, unisono.WithEventStreams(10), unisono.WithCallsAtOnce(8), unisono.WithTimeToWait(0))
		client := one.client(t, nil)
		var agents []agent
		for range 10 {
			agents = append(agents, one.hearing(t, client, "null"))
		}
		books.asks.shuts()
		time.Sleep(20 * time.Second)
		if now, _, _ := books.questions(); now != 2 {
			t.Errorf("%d questions have a place", now)
		}
		books.gets.shuts()
		called := make(chan int, 6)
		for range 6 {
			go func() { called <- one.givesABook(t, client) }()
		}
		synctest.Wait()
		books.gets.opens()
		for range 6 {
			if status := <-called; status != http.StatusOK {
				t.Errorf("no place is left for a call: %d", status)
			}
		}
		id := books.bringBack()
		books.asks.opens()
		for _, agent := range agents {
			agent.hearsOf(t, id)
		}
		if _, atOnce, _ := books.questions(); atOnce != 2 {
			t.Errorf("%d questions had a place", atOnce)
		}
	})
}

// Nothing goes between the copies of a program but what the component keeps.
func TestAnAgentHearsAtAnyCopyOfTheProgram(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books := &returns{}
		one, other := returning(t, books, nil, unisono.WithEventStreams(1)), returning(t, books, nil, unisono.WithEventStreams(1))
		agent := one.hearing(t, one.client(t, nil), "null")
		agent.hearsOf(t, books.bringBack())
		_ = agent.body.Close()
		id := books.bringBack()
		other.hearing(t, other.client(t, nil), `"1"`).hearsOf(t, id)
	})
}

// Also over HTTP/2, where the time that one message has to be taken would end the whole stream.
func TestAStreamOfEventsLastsLongerThanACall(t *testing.T) {
	t.Parallel()
	for name, protocols := range map[string]*http.Protocols{"HTTP/1.1": nil, "HTTP/2": onlyHTTP2()} {
		synctest.Test(t, func(t *testing.T) {
			books := &returns{}
			one := returning(t, books, nil, unisono.WithTimeForACall(time.Second, time.Second), unisono.WithEventStreams(1))
			agent := one.hearing(t, one.client(t, protocols), "null")
			for range 3 {
				agent.hears(t, "heartbeat")
			}
			agent.hearsOf(t, books.bringBack())
			if t.Failed() {
				t.Log(name)
			}
		})
	}
}

// The program does not wait for a question that nobody has asked from outside.
func TestAProgramThatStopsWaitsForNoQuestion(t *testing.T) {
	t.Parallel()
	for name, protocols := range map[string]*http.Protocols{"HTTP/1.1": nil, "HTTP/2": onlyHTTP2()} {
		synctest.Test(t, func(t *testing.T) {
			books := &returns{}
			one := returning(t, books, nil, unisono.WithEventStreams(1))
			client := one.client(t, protocols)
			agent := one.hearing(t, client, "null")
			books.asks.shuts()
			time.Sleep(6 * time.Second)
			if now, _, _ := books.questions(); now != 1 {
				t.Fatalf("%s: %d questions wait", name, now)
			}
			heard := make(chan struct{})
			go func() {
				defer close(heard)
				agent.hearsTheEnd(t)
				client.CloseIdleConnections()
			}()
			one.endsAfter(t, name, 0)
			<-heard
			if now, _, _ := books.questions(); now != 0 {
				t.Errorf("%s: %d questions still wait", name, now)
			}
		})
	}
}

// A program with a server of its own learns from Finish when the agents have heard the end.
func TestFinishWaitsForTheStreamsOfAgents(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, routes := (&returns{}).in(t, nil, unisono.WithEventStreams(1))
		one := serving{aNetwork: newNetwork()}
		server := &http.Server{Handler: routes, ReadHeaderTimeout: time.Second}
		go func() { _ = server.Serve(one) }()
		defer func() { _ = server.Close() }()
		agent := one.hearing(t, one.client(t, nil), "null")
		// Nothing in this network keeps what nobody reads.
		ctx, end := context.WithTimeout(t.Context(), time.Second)
		defer end()
		if err := program.Finish(ctx); err == nil || !strings.Contains(err.Error(), "1 streams go on") {
			t.Errorf("before the agent has heard it: %v", err)
		}
		agent.hearsTheEnd(t)
		if err := program.Finish(t.Context()); err != nil {
			t.Error(err)
		}
	})
}

// The agent hears that it has failed, and the next one may have the place.
func TestAQuestionOfAStreamHasTheTimeOfACall(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books := &returns{}
		one := returning(t, books, nil, unisono.WithTimeForACall(3*time.Second, time.Minute), unisono.WithEventStreams(1))
		agent, begun := one.hearing(t, one.client(t, nil), "null"), time.Now()
		books.asks.shuts()
		if why := agent.hears(t, "error").Params.Error; why.Code != -32603 || !strings.HasPrefix(why.Message, "deadline_exceeded: ") {
			t.Errorf("%+v", why)
		}
		if took := time.Since(begun); took != 8*time.Second {
			t.Errorf("after %s", took)
		}
		books.asks.opens()
		agent.hearsOf(t, books.bringBack())
	})
}

// The first one belongs to the message of the agent, which is over when the stream begins.
func TestEachQuestionOfAStreamBeginsAChainOfCalls(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books, noted := &returns{}, &seen{}
		one := returning(t, books, []unisono.Extension{follows{seen: noted}}, unisono.WithEventStreams(1))
		agent := one.hearing(t, one.client(t, nil), "null")
		noted.expect(t, "the message", listReturned+" ok", "/mcp ok")
		agent.hears(t, "heartbeat")
		_, _, chains := books.questions()
		if len(chains) < 5 || chains[0] != traceOfAgent || slices.Contains(chains[1:], traceOfAgent) {
			t.Errorf("%q", chains)
		}
		slices.Sort(chains)
		if all := len(chains); len(slices.Compact(chains)) != all {
			t.Errorf("not one for each: %q", chains)
		}
	})
}

func TestWhoeverLosesTheRightHearsNoMore(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		books, rights := &returns{}, revokes{areTaken: &atomic.Bool{}}
		one := returning(t, books, []unisono.Extension{rights}, unisono.WithEventStreams(1))
		agent := one.hearing(t, one.client(t, nil), "null")
		rights.areTaken.Store(true)
		_ = books.bringBack()
		if why := agent.hears(t, "terminated").Params.Error; why.Code != -32024 || why.Message != "permission_denied: Not any more." {
			t.Errorf("%+v", why)
		}
		agent.hearsTheEnd(t)
	})
}

// A program that says nothing of it changes nothing for its agents and its proxy.
func TestAProgramSwitchesTheStreamsOn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		for _, one := range []struct {
			options []unisono.Option
			ways    string
		}{
			{nil, `["poll"]`},
			{[]unisono.Option{unisono.WithEventStreams(0)}, `["poll"]`},
			{[]unisono.Option{unisono.WithEventStreams(1)}, `["poll","push"]`},
		} {
			program := returning(t, &returns{}, nil, one.options...)
			text, err := io.ReadAll(program.says(t, program.client(t, nil), "events/list", ""))
			if err != nil || !strings.Contains(string(text), `"delivery":`+one.ways) {
				t.Errorf("%s: %v %s", one.ways, err, text)
			}
		}
	})
	_, err := unisono.NewProgram("library", "0.0.0", both, all, unisono.WithEventStreams(-1))
	refused(t, err, "a program cannot have -1 streams of events")
}
