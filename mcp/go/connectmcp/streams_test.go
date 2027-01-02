package connectmcp_test

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"reflect"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/types/known/structpb"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

const ofTheStream = "io.modelcontextprotocol/subscriptionId"

// A gives is what a program would give to the streams, as a test wants it.
type gives struct {
	most   int
	open   atomic.Int64
	isFull atomic.Bool
	stops  chan struct{}
}

func streams(most int) *gives { return &gives{most: most, stops: make(chan struct{})} }

// Under it stands the place of a call: that of the message, or that of a question.
type placeKey struct{}

func (g *gives) Most() int { return g.most }

func (g *gives) Begin(ctx context.Context) (context.Context, func(), bool) {
	if g.open.Add(1) > int64(g.most) {
		g.open.Add(-1)
		return ctx, nil, false
	}
	return context.WithValue(ctx, placeKey{}, nil), func() { g.open.Add(-1) }, true
}

func (g *gives) Ask(ctx context.Context) (context.Context, func(), bool) {
	ctx, ends := context.WithCancel(ctx)
	return context.WithValue(ctx, placeKey{}, "of a question"), ends, !g.isFull.Load()
}

func (g *gives) ToTake() time.Duration { return time.Minute }

func (g *gives) Stops() <-chan struct{} { return g.stops }

// A program is one whose agents may hear over a stream. Its method gives these answers, one after the other, and the last
// one on and on.
type program struct {
	component

	agents http.Handler
}

func serves(t *testing.T, gives *gives, answers ...any) *program {
	t.Helper()
	var mu sync.Mutex
	made := &program{}
	agents, err := handler(decides(isDecided()), []string{list}, func(string, object) (object, error) {
		mu.Lock()
		defer mu.Unlock()
		next := answers[0]
		if len(answers) > 1 {
			answers = answers[1:]
		}
		if err, isError := next.(*connect.Error); isError {
			return nil, err
		}
		return next.(object), nil //nolint:forcetypeassert // It is one or the other.
	}, &made.component)
	if err != nil {
		t.Fatal(err)
	}
	made.agents = with(gives, agents)
	return made
}

func with(gives *gives, agents http.Handler) http.Handler {
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		agents.ServeHTTP(writer, request.WithContext(connectmcp.WithEventStreams(request.Context(), gives)))
	})
}

// A listener is an agent at the other end of a connection.
type listener struct {
	status  int
	header  http.Header
	from    *bufio.Reader
	hangsUp func()

	to net.Conn
}

func (l *listener) Header() http.Header    { return l.header }
func (l *listener) WriteHeader(status int) { l.status = status }
func (l *listener) Flush()                 {}
func (l *listener) SetWriteDeadline(until time.Time) error {
	return l.to.SetWriteDeadline(until)
}

func (l *listener) Write(text []byte) (int, error) {
	if l.status == 0 {
		l.status = http.StatusOK
	}
	written, err := l.to.Write(text)
	if err != nil {
		// As a server of net/http does it.
		l.hangsUp()
	}
	return written, err
}

// listens opens a stream. Nothing else goes over the connection, so it ends with the answer.
func (p *program) listens(t *testing.T, params object) *listener {
	t.Helper()
	asked := object{"name": decided}
	for name, value := range params {
		asked[name] = value
	}
	return answeredBy(t, p.agents, message{method: "events/stream", names: []string{decided}, params: asked})
}

// wasAsked gives what the method has been asked until the agent hangs up.
func (p *program) wasAsked(by *listener) []asked {
	by.hangsUp()
	synctest.Wait()
	return p.since()
}

func answeredBy(t *testing.T, agents http.Handler, says message) *listener {
	t.Helper()
	ctx, end := context.WithCancel(t.Context())
	from, to := net.Pipe()
	hangsUp := func() { end(); _ = from.Close() }
	t.Cleanup(hangsUp)
	agent := &listener{header: http.Header{}, from: bufio.NewReader(from), to: to, hangsUp: hangsUp}
	request := says.to(ctx, t, "http://library.test/mcp")
	go func() {
		defer func() { _ = to.Close() }()
		agents.ServeHTTP(agent, request)
	}()
	return agent
}

// next is the next message, and nothing at the end. In a test that waits for what never comes the time runs as fast as the
// machine, and the program would ask on and on.
func (l *listener) next(t *testing.T) object {
	t.Helper()
	tooLong := time.AfterFunc(10*time.Minute, l.hangsUp)
	defer tooLong.Stop()
	line, err := l.from.ReadString('\n')
	if errors.Is(err, io.EOF) {
		if line != "" {
			return read(t, line)
		}
		return nil
	}
	if err != nil {
		t.Fatal(err)
	}
	if empty, err := l.from.ReadString('\n'); err != nil || empty != "\n" {
		t.Fatalf("%q ends with %q: %v", line, empty, err)
	}
	text, isOne := strings.CutPrefix(line, "data: ")
	if !isOne {
		t.Fatalf("no message: %s", line)
	}
	return read(t, text)
}

func read(t *testing.T, text string) object {
	t.Helper()
	var said object
	if err := json.Unmarshal([]byte(text), &said); err != nil {
		t.Fatalf("%s: %v", text, err)
	}
	return said
}

// is brings what a test expects to the types that come out of JSON.
func is(t *testing.T, one object) object {
	t.Helper()
	text, err := json.Marshal(one)
	if err != nil {
		t.Fatal(err)
	}
	return read(t, string(text))
}

// hears looks whether the next one is this, with these parameters.
func (l *listener) hears(t *testing.T, what string, params object) {
	t.Helper()
	params["_meta"] = object{ofTheStream: 1}
	expected := is(t, object{"jsonrpc": "2.0", "method": "notifications/events/" + what, "params": params})
	if came := l.next(t); !reflect.DeepEqual(came, expected) {
		t.Fatalf("instead of %v came %v", expected, came)
	}
}

func (l *listener) hearsTheEnd(t *testing.T) {
	t.Helper()
	expected := is(t, object{"jsonrpc": "2.0", "id": 1, "result": object{"resultType": "complete", "_meta": object{ofTheStream: 1}}})
	if came := l.next(t); !reflect.DeepEqual(came, expected) {
		t.Errorf("instead of the end came %v", came)
	}
	if more := l.next(t); more != nil {
		t.Errorf("after the end came %v", more)
	}
}

// nothing new, and the method has come to this mark.
func nothing(mark string) object { return object{"mark": mark} }

func some(mark string, numbers ...int) object {
	var all []any
	for _, number := range numbers {
		all = append(all, decision(number, time.Now()))
	}
	return object{"events": all, "mark": mark}
}

// happened is what an agent hears of the event with this number that stands in an answer.
func happened(number int, told object, cursor string) object {
	all, _ := told["events"].([]any)
	at := slices.IndexFunc(all, func(one any) bool { return in(one, "eventId") == fmt.Sprintf("decision-%d", number) })
	one := all[at]
	return object{"eventId": in(one, "eventId"), "name": decided, "timestamp": in(one, "happenedAt"), "data": one, "cursor": cursor}
}

func active(cursor string, truncated bool) object {
	return object{"cursor": cursor, "truncated": truncated, "heartbeatMs": 30000}
}

func since(mark string) object { return object{"after": mark, "limit": 3.0} }

// isAt looks how long after that it is.
func isAt(t *testing.T, begun time.Time, expected time.Duration) {
	t.Helper()
	if now := time.Since(begun); now != expected {
		t.Errorf("after %s and not %s", now, expected)
	}
}

// Only the last event of an answer has the new mark: whoever goes on from one before it has to get the others again.
func TestWhatIsNewComesIntoTheStream(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		many, more := some("3", 1, 2, 3), some("5", 4, 5)
		program := serves(t, streams(1), nothing("0"), nothing("0"), many, more, nothing("6"))
		begun := time.Now()
		agent := program.listens(t, object{"arguments": object{"orderId": "a"}})
		agent.hears(t, "active", active("0", false))
		isAt(t, begun, 0)
		if agent.status != 200 || agent.header.Get("Content-Type") != "text/event-stream" {
			t.Errorf("%d %v", agent.status, agent.header)
		}
		agent.hears(t, "event", happened(1, many, "0"))
		isAt(t, begun, 10*time.Second)
		agent.hears(t, "event", happened(2, many, "0"))
		agent.hears(t, "event", happened(3, many, "3"))
		// There were as many as it has asked for, so it does not wait.
		agent.hears(t, "event", happened(4, more, "3"))
		agent.hears(t, "event", happened(5, more, "5"))
		isAt(t, begun, 10*time.Second)
		// What does not concern the agent has moved the mark.
		agent.hears(t, "heartbeat", object{"cursor": "6"})
		isAt(t, begun, 40*time.Second)
		expected := []object{{"limit": 3.0}, since("0"), since("0"), since("3"), since("5"), since("6"), since("6")}
		for at, call := range program.wasAsked(agent) {
			one := expected[min(at, len(expected)-1)]
			one["orderId"] = "a"
			if !reflect.DeepEqual(call.input, one) {
				t.Errorf("question %d was %v and not %v", at, call.input, one)
			}
		}
	})
}

// Each question comes in the name of the agent, and belongs to no chain of calls: the stream may last for days. The place
// of the message that has opened it is free again.
func TestEachQuestionIsOneOfItsOwn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		text, err := json.Marshal(decides(isDecided()))
		if err != nil {
			t.Fatal(err)
		}
		type came struct {
			place  any
			header http.Header
		}
		var calls []came
		server := connect.NewServer()
		server.Register(connect.Method{Spec: connect.Spec{Procedure: list, StreamType: connect.StreamTypeUnary}, Handler: func(
			ctx context.Context, _ connect.Spec, stream connect.ServerStream,
		) error {
			info, _ := connect.CallInfoForServerContext(ctx)
			header := http.Header{}
			for name, values := range info.RequestHeader().All() {
				header[http.CanonicalHeaderKey(name)] = values
			}
			calls = append(calls, came{ctx.Value(placeKey{}), header})
			said, err := structpb.NewStruct(nothing("7"))
			if err != nil {
				return err
			}
			return stream.Send(said)
		}})
		agents, err := connectmcp.NewHandler(server, "library", "1.0.0", text)
		if err != nil {
			t.Fatal(err)
		}
		answers := with(streams(1), agents)
		agent := answeredBy(t, http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
			request.Header.Set("Connect-Timeout-Ms", "700")
			request.Header.Set("Traceparent", "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
			answers.ServeHTTP(writer, request.WithContext(context.WithValue(request.Context(), placeKey{}, "of the message")))
		}), message{method: "events/stream", names: []string{decided}, params: object{"name": decided, "cursor": "7"}})
		agent.hears(t, "active", active("7", false))
		agent.hears(t, "heartbeat", object{"cursor": "7"})
		agent.hangsUp()
		synctest.Wait()
		if len(calls) < 5 {
			t.Fatalf("%v", calls)
		}
		first := calls[0]
		isOfAnna(t, asked{header: first.header})
		if first.place != "of the message" || first.header.Get("Connect-Timeout-Ms") != "700" {
			t.Errorf("the first: %v", first)
		}
		for _, call := range calls[1:] {
			if call.place != "of a question" || call.header.Get("Authorization") != "Bearer of-anna" ||
				call.header.Get("Traceparent") != "" || call.header.Get("Connect-Timeout-Ms") != "" {
				t.Errorf("not one of its own: %v", call)
			}
		}
	})
}

// It hears when something is missing, at the beginning and later.
func TestAnAgentGoesOnWhereItWas(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		tooOld, news := connect.NewError(connect.CodeOutOfRange, "It is too old."), some("8", 8)
		program := serves(t, streams(1), news, tooOld, nothing("20"), nothing("20"))
		agent := program.listens(t, object{"cursor": "7"})
		agent.hears(t, "active", active("7", false))
		agent.hears(t, "event", happened(8, news, "8"))
		agent.hears(t, "active", active("20", true))
		agent.hears(t, "heartbeat", object{"cursor": "20"})
		expected := []object{since("7"), since("8"), {"limit": 3.0}, since("20")}
		for at, call := range program.wasAsked(agent)[:4] {
			if !reflect.DeepEqual(call.input, expected[at]) {
				t.Errorf("question %d was %v and not %v", at, call.input, expected[at])
			}
		}

		agent = serves(t, streams(1), tooOld, nothing("20")).listens(t, object{"cursor": "7"})
		agent.hears(t, "active", active("20", true))
	})
}

// It concerns only what the agent catches up with. What comes afterwards is new, also when it is late.
func TestWhatIsTooOldIsLeftOutAtTheBeginning(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		old := func(number int) object { return decision(number, time.Now().Add(-time.Minute)) }
		first := object{"events": []any{old(1), old(2), decision(3, time.Now())}, "mark": "3"}
		third := object{"events": []any{old(5)}, "mark": "5"}
		program := serves(t, streams(1), first, object{"events": []any{old(4)}, "mark": "4"}, third, nothing("5"))
		agent := program.listens(t, object{"cursor": "0", "maxAgeMs": 1000})
		agent.hears(t, "active", active("0", true))
		agent.hears(t, "event", happened(3, first, "3"))
		agent.hears(t, "active", active("3", true))
		agent.hears(t, "event", happened(5, third, "5"))
	})
}

func TestAnAgentSaysHowLongTheStreamMayBeSilent(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := serves(t, streams(1), nothing("7"))
		for _, one := range []struct {
			wish    any
			granted time.Duration
		}{{nil, 30 * time.Second}, {15000, 15 * time.Second}, {0, 5 * time.Second}, {uint64(math.MaxUint64), 30 * time.Second}} {
			agent, begun := program.listens(t, object{"heartbeatMs": one.wish}), time.Now()
			if granted := in(agent.next(t), "params", "heartbeatMs"); granted != float64(one.granted.Milliseconds()) {
				t.Errorf("%v: %v", one.wish, granted)
			}
			for beat := range 2 {
				agent.hears(t, "heartbeat", object{"cursor": "7"})
				isAt(t, begun, time.Duration(beat+1)*one.granted)
			}
			agent.hangsUp()
			synctest.Wait()
		}
		for _, wrong := range []any{-1, "soon"} {
			if said := program.listens(t, object{"heartbeatMs": wrong}).next(t); codeIn(said) != -32602 {
				t.Errorf("%v: %v", wrong, said)
			}
		}
	})
}

// Ordinary calls go first. The agent hears that the stream is alive all the same.
func TestAQuestionWaitsForAPlace(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		gives, news := streams(1), some("8", 8)
		program := serves(t, gives, nothing("7"), news, nothing("8"))
		agent := program.listens(t, object{})
		agent.hears(t, "active", active("7", false))
		gives.isFull.Store(true)
		for range 3 {
			agent.hears(t, "heartbeat", object{"cursor": "7"})
		}
		if calls := program.since(); len(calls) != 1 {
			t.Errorf("%v", calls)
		}
		gives.isFull.Store(false)
		begun := time.Now()
		agent.hears(t, "event", happened(8, news, "8"))
		if waited := time.Since(begun); waited > time.Second {
			t.Errorf("only after %s", waited)
		}
	})
}

// As it does when it asks by itself, and there is no stream that somebody would have to end.
func TestWhoeverMayNotHearOfItIsToldSoAtOnce(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		gives := streams(1)
		for code, number := range map[connect.Code]float64{
			connect.CodePermissionDenied: -32024, connect.CodeNotFound: -32602, connect.CodeInvalidArgument: -32602,
			connect.CodeUnavailable: -32603, connect.CodeUnauthenticated: 0,
		} {
			agent := serves(t, gives, connect.NewError(code, "Not for you.")).listens(t, object{})
			said := agent.next(t)
			if codeIn(said) != number {
				t.Errorf("%s: %v", code, said)
			}
			// An agent begins to sign in only by the status.
			if isStranger := number == 0; isStranger != (agent.status == 401) || isStranger != (said["code"] == "unauthenticated") {
				t.Errorf("%s: %d %v", code, agent.status, said)
			}
			if open := gives.open.Load(); open != 0 {
				t.Errorf("%s: %d are open", code, open)
			}
		}
	})
}

// What ends it for good the agent hears first. With a token that has run out it comes again.
func TestAStreamEndsWhenTheAgentMayHearNoMore(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		for code, number := range map[connect.Code]int{
			connect.CodePermissionDenied: -32024, connect.CodeNotFound: -32602, connect.CodeInvalidArgument: -32602, connect.CodeUnauthenticated: 0,
		} {
			gives := streams(1)
			agent := serves(t, gives, nothing("7"), connect.NewError(code, "Not any more.")).listens(t, object{})
			agent.hears(t, "active", active("7", false))
			if number != 0 {
				agent.hears(t, "terminated", object{"error": object{"code": number, "message": code.String() + ": Not any more."}})
			}
			agent.hearsTheEnd(t)
			if open := gives.open.Load(); open != 0 {
				t.Errorf("%s: %d are open", code, open)
			}
		}
	})
}

// It says so once, and not each time that it has asked in vain.
func TestAStreamOutlastsAMethodThatCannotAnswer(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		notNow, news := connect.NewError(connect.CodeUnavailable, "Not now."), some("8", 8)
		program := serves(t, streams(1), nothing("7"), notNow, notNow, object{}, nothing("7"), notNow, news, nothing("8"))
		agent := program.listens(t, object{})
		agent.hears(t, "active", active("7", false))
		for range 2 {
			agent.hears(t, "error", object{"error": object{"code": -32603, "message": "unavailable: Not now."}})
		}
		agent.hears(t, "event", happened(8, news, "8"))
	})
}

// There is a limit for all of them, and one that has ended counts no more.
func TestNoMoreStreamsThanThereMayBe(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		gives := streams(2)
		program := serves(t, gives, nothing("7"))
		first, second := program.listens(t, object{}), program.listens(t, object{})
		first.hears(t, "active", active("7", false))
		second.hears(t, "active", active("7", false))
		third := program.listens(t, object{})
		said := third.next(t)
		if codeIn(said) != -32025 || !reflect.DeepEqual(in(said, "error", "data"), any(object{"limit": "subscriptions", "max": 2.0})) ||
			said["id"] != 1.0 || said["jsonrpc"] != "2.0" || third.header.Get("Content-Type") != "application/json" {
			t.Errorf("%v %v", third.header, said)
		}
		first.hangsUp()
		synctest.Wait()
		if open := gives.open.Load(); open != 1 {
			t.Errorf("%d are open", open)
		}
		program.listens(t, object{}).hears(t, "active", active("7", false))
	})
}

func TestAProgramThatStopsEndsItsStreams(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		gives := streams(1)
		agent := serves(t, gives, nothing("7")).listens(t, object{})
		agent.hears(t, "active", active("7", false))
		begun := time.Now()
		close(gives.stops)
		agent.hearsTheEnd(t)
		isAt(t, begun, 0)
	})
}

// Nobody else could have its place then.
func TestAnAgentThatReadsNothingIsGivenUp(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		gives := streams(1)
		_ = serves(t, gives, nothing("7")).listens(t, object{})
		time.Sleep(59 * time.Second)
		if open := gives.open.Load(); open != 1 {
			t.Errorf("before its time %d are open", open)
		}
		time.Sleep(2 * time.Second)
		if open := gives.open.Load(); open != 0 {
			t.Errorf("%d are open", open)
		}
	})
}

// Whoever does not run streams says so, and does not hear that there is no event.
// Of a large message nothing stays that nobody needs any more: there may be very many streams. It is no parallel test,
// because it looks at the memory of all.
func TestAStreamDoesNotKeepTheMessageThatHasOpenedIt(t *testing.T) { //nolint:paralleltest // As it says.
	const many = 20
	large := slices.Repeat([]any{[]any{0}}, 240_000)
	megabytes := func() uint64 {
		runtime.GC()
		var has runtime.MemStats
		runtime.ReadMemStats(&has)
		return has.HeapAlloc >> 20
	}
	synctest.Test(t, func(t *testing.T) {
		program := serves(t, streams(many), nothing("7"))
		before := megabytes()
		for number := range many {
			params := object{"nobody": large}
			if number%2 == 0 {
				params = object{"_meta": object{"nobody": large}}
			}
			agent := program.listens(t, params)
			agent.hears(t, "active", active("7", false))
		}
		synctest.Wait()
		if after := megabytes(); after > before+10 {
			t.Errorf("%d MB, and before %d", after, before)
		}
	})
}

func TestAnAgentLearnsInWhichWaysItCanHear(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		with := serves(t, streams(1), nothing("7")).agents
		without, err := handler(decides(isDecided()), []string{list}, always(nothing("7")), &component{})
		if err != nil {
			t.Fatal(err)
		}
		for ways, agents := range map[string]http.Handler{"[poll push]": with, "[poll]": without} {
			said := answeredBy(t, agents, message{method: "events/list"}).next(t)
			events, _ := in(said, "result", "events").([]any)
			if len(events) != 1 || fmt.Sprint(in(events[0], "delivery")) != ways {
				t.Errorf("%s: %v", ways, said)
			}
		}
	})
}
