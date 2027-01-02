package unisono_test

import (
	"context"
	"errors"
	"fmt"
	"iter"
	"maps"
	"math/rand/v2"
	"net"
	"net/http"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"golang.org/x/net/dns/dnsmessage"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// One component publishes, and another one has subscribed to the method that streams it: in the same program, where the time
// is that of the test, and over the network.

// most is how many messages may wait for a subscriber, beside the one that it is at.
const most = 10_000

const watchReturns = "/library.books.v1.BooksService/WatchReturns"

type (
	back = *booksv1.ReturnedBook
	told = *booksv1.WatchReturnsResponse
)

// book is one that comes back.
func book(id string) back {
	return booksv1.ReturnedBook_builder{EventId: &id, Book: booksv1.Book_builder{Id: &id, Title: proto.String(private)}.Build()}.Build()
}

// shelf tells of the books that come back.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler

	returned unisono.Publisher[back]
	// before does what it has to before it listens, and may refuse.
	before func(ctx context.Context) error
	// listen counts those who listen, and asked all who ever have.
	listen, asked *atomic.Int64
}

func newShelf(program *unisono.Program) shelf {
	return shelf{returned: program.Publisher[back](), listen: &atomic.Int64{}, asked: &atomic.Int64{}}
}

func (s shelf) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }

func (s shelf) WatchReturns(ctx context.Context, asked *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	if s.before != nil {
		if err := s.before(ctx); err != nil {
			return err
		}
	}
	all := s.returned.All(ctx)
	s.asked.Add(1)
	s.listen.Add(1)
	defer s.listen.Add(-1)
	for returned := range all {
		if asked.HasBookId() && asked.GetBookId() != returned.GetBook().GetId() {
			continue
		}
		if err := to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build()); err != nil {
			return err
		}
	}
	return nil
}

// GetBook publishes the book a while after it was asked.
func (s shelf) GetBook(ctx context.Context, asked *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	time.Sleep(time.Second)
	for range 5 {
		s.returned.Publish(book(asked.GetId()))
	}
	return logic{}.GetBook(ctx, wanted("a-book"))
}

// subscribed lets receive hear of all books that come back to this neighbour.
func subscribed(t *testing.T, program *unisono.Program, to *connect.Client, receive func(context.Context, told) error) {
	t.Helper()
	if err := watches(t.Context(), program, to, receive); err != nil {
		t.Fatal(err)
	}
}

func watches(ctx context.Context, program *unisono.Program, to *connect.Client, receive func(context.Context, told) error) error {
	return program.Subscribe(ctx, booksv1.NewBooksServiceClient(to).WatchReturns, &booksv1.WatchReturnsRequest{}, receive)
}

// near makes a program with a shelf, and gives the way to it through memory. It ends with the test.
func near(t *testing.T, program *unisono.Program) (shelf, *connect.Client) {
	t.Helper()
	books := newShelf(program)
	t.Cleanup(func() { finished(t, program) })
	return books, program.Nearby(component(t, program, books.component))
}

func finished(t *testing.T, program *unisono.Program) {
	t.Helper()
	ctx, end := context.WithTimeout(context.WithoutCancel(t.Context()), time.Hour)
	defer end()
	if err := program.Finish(ctx); err != nil {
		t.Error(err)
	}
}

// inbox keeps what a subscriber has got.
type inbox struct {
	mu   sync.Mutex
	got  []string
	does func(ctx context.Context, id string) error
}

func (i *inbox) receive(ctx context.Context, one told) error {
	id := one.GetReturned().GetEventId()
	i.mu.Lock()
	i.got = append(i.got, id)
	i.mu.Unlock()
	if i.does == nil {
		return nil
	}
	return i.does(ctx, id)
}

func (i *inbox) all() []string {
	i.mu.Lock()
	defer i.mu.Unlock()
	return slices.Clone(i.got)
}

// has looks at all that came since the last time.
func (i *inbox) has(t *testing.T, whose string, expected ...string) {
	t.Helper()
	i.mu.Lock()
	defer i.mu.Unlock()
	if !slices.Equal(i.got, expected) {
		t.Errorf("%s: expected %s and got %s", whose, short(expected), short(i.got))
	}
	i.got = nil
}

func short(all []string) string {
	if len(all) > 20 {
		return fmt.Sprintf("%d from %q to %q", len(all), all[0], all[len(all)-1])
	}
	return fmt.Sprintf("%q", all)
}

// counted gives the numbers from the first to the last.
func counted(first, last int) (all []string) {
	for one := first; one <= last; one++ {
		all = append(all, strconv.Itoa(one))
	}
	return all
}

// pass lets so much time go by, and all do what they have to do by then.
func pass(most time.Duration) {
	time.Sleep(most)
	synctest.Wait()
}

// comes waits until this is so.
func awaited(t *testing.T, what string, is func() bool) {
	t.Helper()
	for end := time.Now().Add(20 * time.Second); !is(); time.Sleep(time.Millisecond) {
		if time.Now().After(end) {
			t.Fatalf("%s does not come", what)
		}
	}
}

// saysOf gives the lines of the log about the subscribers of this test.
func saysOf(t *testing.T, has map[string]string) []map[string]string {
	t.Helper()
	return slices.DeleteFunc(logged.lines(t, has), func(line map[string]string) bool {
		return !strings.Contains(line["subscriber"], t.Name()+".")
	})
}

// far lets a program with a shelf answer at this address, until it is told to stop.
type far struct {
	shelf

	address string
	// stop ends when the program has ended.
	stop func()
}

// ofItsOwn is an address that nobody takes while its program is away. Whoever asks the system for a free port, as all other
// tests do, gets one of 32768 or more.
func ofItsOwn(t *testing.T) string {
	t.Helper()
	for range 100 {
		address := "127.0.0.1:" + strconv.Itoa(20_000+rand.N(5000))
		if network, err := new(net.ListenConfig).Listen(t.Context(), "tcp", address); err == nil {
			_ = network.Close()
			return address
		}
	}
	t.Fatal("no port is free")
	return ""
}

func answers(t *testing.T, at string, program *unisono.Program) far {
	t.Helper()
	books := newShelf(program)
	routes, err := program.Open(component(t, program, books.component))
	if err != nil {
		t.Fatal(err)
	}
	network, err := new(net.ListenConfig).Listen(t.Context(), "tcp", at)
	if err != nil {
		t.Fatal(err)
	}
	ctx, stop := context.WithCancel(context.WithoutCancel(t.Context()))
	ended := make(chan struct{})
	go func() {
		defer close(ended)
		if err := program.Serve(ctx, network, routes); err != nil {
			t.Error(err)
		}
	}()
	one := far{books, network.Addr().String(), func() { stop(); <-ended }}
	t.Cleanup(one.stop)
	return one
}

// byNetwork is how a neighbour in another program is called.
func byNetwork() map[string][]unisono.Way {
	return map[string][]unisono.Way{"HTTP/1.1": nil, "HTTP/2": {unisono.OverHTTP2()}, "gRPC": {unisono.OverGRPC()}}
}

func wayTo(t *testing.T, program *unisono.Program, address string, ways ...unisono.Way) *connect.Client {
	t.Helper()
	to, err := program.At("http://"+address, ways...)
	if err != nil {
		t.Fatal(err)
	}
	return to
}

// For a subscriber it is the same whether the neighbour lives in its program: each message comes once and in its order, for
// longer than any call may take, and whoever asks for one book hears of that one.
func TestASubscriberGetsWhatIsPublishedWhereverTheNeighbourLives(t *testing.T) {
	t.Parallel()
	const call = 300 * time.Millisecond
	for how, ways := range byNetwork() {
		t.Run(how, func(t *testing.T) {
			t.Parallel()
			there, here := answers(t, "127.0.0.1:0", library(t, unisono.WithTimeForACall(call, call), unisono.WithTimeToRest(call))), library(t)
			t.Cleanup(func() { finished(t, here) })
			holds(t, here, wayTo(t, here, there.address, ways...), there.shelf, func() { time.Sleep(4 * call) }, there.stop)
		})
	}
	t.Run("memory", func(t *testing.T) {
		t.Parallel()
		synctest.Test(t, func(t *testing.T) {
			program := library(t)
			books, to := near(t, program)
			holds(t, program, to, books, func() { time.Sleep(time.Hour) }, func() { finished(t, program) })
		})
	})
}

func holds(t *testing.T, program *unisono.Program, to *connect.Client, books shelf, aWhile, stop func()) {
	t.Helper()
	all, seven := &inbox{}, &inbox{}
	subscribed(t, program, to, all.receive)
	asksForSeven := booksv1.WatchReturnsRequest_builder{BookId: proto.String("7")}.Build()
	if err := program.Subscribe(t.Context(), booksv1.NewBooksServiceClient(to).WatchReturns, asksForSeven, seven.receive); err != nil {
		t.Fatal(err)
	}
	awaited(t, "the beginning", func() bool { return books.listen.Load() == 2 })
	books.returned.Publish(book("0"))
	aWhile()
	for _, id := range counted(1, 1000) {
		books.returned.Publish(book(id))
	}
	if many := books.asked.Load(); many != 2 {
		t.Errorf("two subscribers have asked %d times", many)
	}
	// The program that publishes ends, and gives all the rest before.
	stop()
	awaited(t, "the last one", func() bool { return len(all.all()) >= 1001 })
	all.has(t, "one that asks for all", counted(0, 1000)...)
	seven.has(t, "one that asks for a book", "7")
}

// Two subscribers in the program of the publisher are as far from each other as two in two programs.
func TestASubscriberMayChangeWhatItGets(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := near(t, program)
		var got atomic.Int64
		for range 2 {
			subscribed(t, program, to, func(_ context.Context, one told) error {
				if !proto.Equal(one.GetReturned(), book("one")) {
					t.Errorf("it got %v", one)
				}
				got.Add(1)
				one.GetReturned().GetBook().SetTitle("another title")
				return nil
			})
		}
		one := book("one")
		books.returned.Publish(one)
		synctest.Wait()
		if got.Load() != 2 || one.GetBook().GetTitle() != private {
			t.Errorf("%d got it, and the title is %q now", got.Load(), one.GetBook().GetTitle())
		}
	})
}

// Whoever publishes waits for nobody. One who is too slow gets what waits for them, without a hole, and then the end.
func TestTheStreamOfWhoeverIsTooSlowEndsWithAnError(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := near(t, program)
		goes := make(chan struct{})
		slow, quick := &inbox{does: func(context.Context, string) error { <-goes; return nil }}, &inbox{}
		subscribed(t, program, to, func(ctx context.Context, one told) error { return slow.receive(ctx, one) })
		subscribed(t, program, to, quick.receive)
		for _, id := range counted(0, most+5) {
			books.returned.Publish(book(id))
			synctest.Wait()
		}
		quick.has(t, "the quick one", counted(0, most+5)...)
		close(goes)
		synctest.Wait()
		slow.has(t, "the slow one", counted(0, most)...)
		if said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe"}); len(said) != 1 || said[0]["code"] != "resource_exhausted" {
			t.Errorf("the log says %v", said)
		}
		// It asks again by itself.
		pass(2 * time.Second)
		books.returned.Publish(book("after it"))
		synctest.Wait()
		slow.has(t, "the slow one", "after it")
		quick.has(t, "the quick one", "after it")
	})
}

// The same holds for a program that is none of ours, whatever it asks with.
func TestWhoeverListensFromOutsideHearsThatTheyAreTooSlow(t *testing.T) {
	t.Parallel()
	for how, ways := range byNetwork() {
		t.Run(how, func(t *testing.T) {
			t.Parallel()
			there := answers(t, "127.0.0.1:0", library(t))
			stream, err := booksv1.NewBooksServiceClient(wayTo(t, library(t), there.address, ways...)).WatchReturns(t.Context(), &booksv1.WatchReturnsRequest{})
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = stream.Close() }()
			awaited(t, "the beginning", func() bool { return there.listen.Load() == 1 })
			large, sent := strings.Repeat(" ", 4096), 0
			for ; there.listen.Load() == 1 && sent < 10*most; sent++ {
				one := book(strconv.Itoa(sent))
				one.GetBook().SetTitle(large)
				there.returned.Publish(one)
				if sent == 3*most {
					break
				}
			}
			for next := 0; ; next++ {
				one, err := stream.Receive()
				if err != nil {
					if connect.CodeOf(err) != connect.CodeResourceExhausted || next <= most || next > sent {
						t.Errorf("after %d of %d messages: %v", next, sent, err)
					}
					return
				}
				if id := one.GetReturned().GetEventId(); id != strconv.Itoa(next) {
					t.Fatalf("after %d comes %s", next-1, id)
				}
			}
		})
	}
}

// Whoever takes nothing keeps neither a place nor what waits for them for ever.
func TestWhoeverTakesNothingIsLeftAlone(t *testing.T) {
	t.Parallel()
	for how, ways := range byNetwork() {
		t.Run(how, func(t *testing.T) {
			t.Parallel()
			there := answers(t, "127.0.0.1:0", library(t, unisono.WithTimeForACall(time.Second, time.Second)))
			stream, err := booksv1.NewBooksServiceClient(wayTo(t, library(t), there.address, ways...)).WatchReturns(t.Context(), &booksv1.WatchReturnsRequest{})
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = stream.Close() }()
			awaited(t, "the beginning", func() bool { return there.listen.Load() == 1 })
			one := book("one")
			one.GetBook().SetTitle(strings.Repeat(" ", 1<<20))
			for range 20 {
				there.returned.Publish(one)
			}
			awaited(t, "its end", func() bool { return there.listen.Load() == 0 })
		})
	}
}

// stumbles does not do what some of the data want.
func stumbles(_ context.Context, id string) error {
	switch id {
	case "error":
		return errors.New(private)
	case "code":
		return connect.NewError(connect.CodeUnavailable, private)
	case "panic":
		panic(private)
	}
	return nil
}

func TestAnErrorAndAPanicEndNothingElse(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := around(t, unisono.LogCalls())
		books, to := near(t, program)
		bad, good := &inbox{does: stumbles}, &inbox{}
		subscribed(t, program, to, func(ctx context.Context, one told) error { return bad.receive(ctx, one) })
		subscribed(t, program, to, good.receive)
		all := []string{"first", "error", "second", "code", "panic", "last"}
		for _, id := range all {
			books.returned.Publish(book(id))
		}
		// Nothing is tried again.
		pass(time.Hour)
		bad.has(t, "the bad one", all...)
		good.has(t, "the good one", all...)
		said := saysOf(t, map[string]string{"level": "ERROR", "part": "unisono/subscribe", "data": "library.books.v1.WatchReturnsResponse"})
		if len(said) != 3 || said[0]["types"] != "*errors.errorString" || said[1]["code"] != "unavailable" || said[2]["code"] != "internal" {
			t.Errorf("the log says %v", said)
		}
		if broke := logged.lines(t, map[string]string{"part": "unisono/panic", "data": "library.books.v1.WatchReturnsResponse"}); len(broke) == 0 ||
			!strings.Contains(broke[0]["place"], "subscribe_test.go:") {
			t.Errorf("the log says of the panic %v", broke)
		}
		var codes, chains []string
		for _, line := range saysOf(t, map[string]string{"level": "INFO", "part": "unisono/log", "msg": "received"}) {
			codes, chains = append(codes, line["code"]), append(chains, line["trace"])
		}
		expect(t, codes, "ok", "unknown", "ok", "unavailable", "internal", "ok")
		// Each message is the beginning of a chain.
		slices.Sort(chains)
		if many := len(slices.Compact(chains)); many != len(all) || len(chains[0]) != 32 {
			t.Errorf("there are %d chains for %d messages", many, len(all))
		}
	})
}

// A test ends its goroutine when it fails. That ends the stream, which is asked for again.
func TestASubscriberThatEndsItsGoroutineEndsNothingElse(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := near(t, program)
		kept, other := &inbox{does: func(_ context.Context, id string) error {
			if id == "1" {
				runtime.Goexit()
			}
			return nil
		}}, &inbox{}
		subscribed(t, program, to, kept.receive)
		subscribed(t, program, to, other.receive)
		books.returned.Publish(book("1"))
		pass(2 * time.Second)
		books.returned.Publish(book("2"))
		synctest.Wait()
		kept.has(t, "it", "1", "2")
		other.has(t, "another one", "1", "2")
	})
}

type readerKey struct{}

func TestASubscriberWorksInNobodysName(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeForACall(30*time.Second, 40*time.Second))
		books, to := near(t, program)
		come := make(chan context.Context, 1)
		header := connect.Header{}
		header.Set("Traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")
		trace, _ := unisono.ReadTrace(&header)
		ctx, leave := context.WithTimeout(unisono.WithTrace(context.WithValue(t.Context(), readerKey{}, "ben"), trace), time.Millisecond)
		if err := watches(ctx, program, to, func(ctx context.Context, _ told) error {
			come <- ctx
			time.Sleep(time.Second)
			return ctx.Err()
		}); err != nil {
			t.Fatal(err)
		}
		leave()
		// The end of that context is not the end of the subscription.
		pass(time.Minute)
		books.returned.Publish(book("one"))
		synctest.Wait()
		if len(come) == 0 {
			t.Fatal("nothing came")
		}
		inside := <-come
		if inside.Value(readerKey{}) != nil {
			t.Error("it knows who has subscribed")
		}
		if its, has := unisono.TraceOf(inside); has {
			t.Errorf("its place is %v", its)
		}
		if until, _ := inside.Deadline(); time.Until(until) != 40*time.Second {
			t.Errorf("it has time for %s", time.Until(until))
		}
		pass(time.Second)
	})
}

func TestTheLogSaysThatTheWorkOfASubscriberGoesOnAfterItsTime(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeForACall(time.Second, 2*time.Second))
		books, to := near(t, program)
		subscribed(t, program, to, func(context.Context, told) error { time.Sleep(time.Minute); return nil })
		books.returned.Publish(book("one"))
		pass(10 * time.Second)
		if said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe"}); len(said) != 1 || said[0]["msg"] != "the work of a subscriber goes on after its time" {
			t.Errorf("the log says %v", said)
		}
		pass(time.Minute)
	})
}

func TestAnEmptyPublisherReachesNobody(t *testing.T) {
	t.Parallel()
	none := unisono.Publisher[back]{}
	none.Publish(book("one"))
	for range none.All(t.Context()) {
		t.Error("something came")
	}
}

// refusal gives this error as often as it is asked, until it is told another one.
type refusal struct{ atomic.Pointer[connect.Error] }

func (r *refusal) before(context.Context) error {
	if why := r.Load(); why != nil {
		return why
	}
	return nil
}

func TestANeighbourInTheProgramRefusesTheOneWhoSubscribes(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, no := newShelf(program), &refusal{}
		books.before = no.before
		to, kept := program.Nearby(component(t, program, books.component)), &inbox{}
		t.Cleanup(func() { finished(t, program) })
		no.Store(connect.NewError(connect.CodePermissionDenied, "Not today."))
		refused(t, watches(t.Context(), program, to, kept.receive), "permission_denied: Not today.")
		wrong := booksv1.WatchReturnsRequest_builder{BookId: proto.String("NO SUCH NUMBER")}.Build()
		if err := program.Subscribe(t.Context(), booksv1.NewBooksServiceClient(to).WatchReturns, wrong, kept.receive); connect.CodeOf(err) != connect.CodeInvalidArgument {
			t.Errorf("a wrong question: %v", err)
		}
		// Nobody has to begin before another one.
		no.Store(connect.NewError(connect.CodeUnavailable, "Not yet."))
		subscribed(t, program, to, func(ctx context.Context, one told) error { return kept.receive(ctx, one) })
		pass(10 * time.Second)
		if said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe"}); len(said) != 1 || said[0]["code"] != "unavailable" {
			t.Errorf("the log says %v", said)
		}
		no.Store(nil)
		pass(2 * time.Second)
		books.returned.Publish(book("one"))
		synctest.Wait()
		kept.has(t, "it", "one")
		pass(time.Minute)
		if said := saysOf(t, map[string]string{"level": "INFO", "part": "unisono/subscribe"}); len(said) != 1 || said[0]["msg"] != "the neighbour is heard again" {
			t.Errorf("the log says %v", said)
		}
	})
}

func TestNobodySubscribesOverMCP(t *testing.T) {
	t.Parallel()
	program := library(t)
	refused(t, watches(t.Context(), program, wayTo(t, program, "127.0.0.1:1", unisono.OverMCP("/mcp")), (&inbox{}).receive),
		"unimplemented: A tool of MCP does not stream.")
}

// loops gives its answers from somewhere else than a publisher.
type loops struct {
	booksv1.UnimplementedBooksServiceHandler

	does func(ctx context.Context, to booksv1.BooksServiceWatchReturnsServerStream) error
}

func (l loops) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, l) }

func (l loops) WatchReturns(ctx context.Context, _ *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	return l.does(ctx, to)
}

func telling(id string) told { return booksv1.WatchReturnsResponse_builder{Returned: book(id)}.Build() }

// A method that says nothing until something has happened lets whoever calls wait for the beginning.
func TestAMethodWithASourceOfItsOwnSaysThatItHasBegun(t *testing.T) {
	t.Parallel()
	for name, says := range map[string]bool{"it says so": true, "it does not": false} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				program, kept := library(t), &inbox{}
				books := loops{does: func(ctx context.Context, to booksv1.BooksServiceWatchReturnsServerStream) error {
					if says {
						if err := to.SendHeaders(); err != nil {
							return err
						}
					}
					for which := 1; ; which++ {
						select {
						case <-ctx.Done():
							return nil
						case <-time.After(time.Minute):
							if err := to.Send(telling(strconv.Itoa(which))); err != nil {
								return err
							}
						}
					}
				}}
				begun := time.Now()
				err := watches(t.Context(), program, program.Nearby(component(t, program, books.component)), kept.receive)
				if !says {
					refused(t, err, "deadline_exceeded: "+watchReturns+" has not begun to answer in 30s. It has to call SendHeaders.")
					return
				}
				if err != nil || time.Since(begun) > 0 {
					t.Errorf("after %s: %v", time.Since(begun), err)
				}
				pass(150 * time.Second)
				// It ends when the program does, and not at the end of its time.
				begun = time.Now()
				finished(t, program)
				if took := time.Since(begun); took > time.Second {
					t.Errorf("it ends after %s", took)
				}
				kept.has(t, "it", "1", "2")
			})
		})
	}
}

// A method that ends its stream by itself has said all. One that has broken has not.
func TestOnlyAStreamThatEndsWellIsOver(t *testing.T) {
	t.Parallel()
	for name, one := range map[string]struct {
		ends error
		asks int64
	}{"well": {nil, 1}, "with an error": {errors.New(private), 2}, "with a refusal": {connect.NewError(connect.CodePermissionDenied, "Gone."), 2}} {
		ended := func(asked *atomic.Int64) loops {
			return loops{does: func(ctx context.Context, to booksv1.BooksServiceWatchReturnsServerStream) error {
				if asked.Add(1) > 1 {
					_ = to.SendHeaders()
					<-ctx.Done()
					return nil
				}
				if err := to.Send(telling("the last")); err != nil {
					return err
				}
				return one.ends
			}}
		}
		t.Run(name+", in memory", func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				program, kept, asked := library(t), &inbox{}, &atomic.Int64{}
				subscribed(t, program, program.Nearby(component(t, program, ended(asked).component)), kept.receive)
				pass(3 * time.Second)
				kept.has(t, "it", "the last")
				if many := asked.Load(); many != one.asks {
					t.Errorf("it is asked %d times", many)
				}
				finished(t, program)
			})
		})
		t.Run(name+", over the network", func(t *testing.T) {
			t.Parallel()
			program, kept, asked := library(t), &inbox{}, &atomic.Int64{}
			address := open(t, program, component(t, program, ended(asked).component))
			t.Cleanup(func() { finished(t, program) })
			subscribed(t, program, wayTo(t, program, strings.TrimPrefix(address, "http://")), kept.receive)
			awaited(t, "the message", func() bool { return len(kept.all()) == 1 })
			time.Sleep(2 * time.Second)
			if many := asked.Load(); many != one.asks {
				t.Errorf("it is asked %d times", many)
			}
		})
	}
}

// What no protocol carries does not pass in memory either.
func TestAStreamInMemoryHoldsToWhatTheNetworkCarries(t *testing.T) {
	t.Parallel()
	large, strange := telling("large"), telling("strange")
	large.GetReturned().GetBook().SetTitle(strings.Repeat(" ", 2000))
	strange.GetReturned().GetBook().SetTitle("Dracula \xff")
	for name, one := range map[string]struct {
		says told
		code connect.Code
	}{"too large": {large, connect.CodeResourceExhausted}, "no text": {strange, connect.CodeInternal}} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				program, said := library(t, unisono.WithLargestMessage(1000)), make(chan error, 10)
				books := loops{does: func(_ context.Context, to booksv1.BooksServiceWatchReturnsServerStream) error {
					err := to.Send(one.says)
					said <- err
					return err
				}}
				kept, to := &inbox{}, program.Nearby(component(t, program, books.component))
				subscribed(t, program, to, kept.receive)
				synctest.Wait()
				if err := <-said; connect.CodeOf(err) != one.code {
					t.Errorf("a subscriber: %v", err)
				}
				stream, err := booksv1.NewBooksServiceClient(to).WatchReturns(t.Context(), &booksv1.WatchReturnsRequest{})
				if err != nil {
					t.Fatal(err)
				}
				if _, err := stream.Receive(); connect.CodeOf(err) != one.code {
					t.Errorf("whoever reads the stream: %v", err)
				}
				_ = stream.Close()
				kept.has(t, "it")
				finished(t, program)
			})
		})
	}
}

// Whoever asks for a stream and goes leaves nothing behind, and so does a method that asks for all and does not listen.
func TestAStreamEndsWithWhoeverListens(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		returned, ended := program.Publisher[back](), make(chan struct{})
		books := loops{does: func(ctx context.Context, _ booksv1.BooksServiceWatchReturnsServerStream) error {
			defer close(ended)
			_ = returned.All(ctx)
			for range returned.All(ctx) {
				break
			}
			<-ctx.Done()
			return ctx.Err()
		}}
		ctx, leave := context.WithCancel(t.Context())
		stream, err := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, books.component))).WatchReturns(ctx, &booksv1.WatchReturnsRequest{})
		if err != nil {
			t.Fatal(err)
		}
		go func() { _, _ = stream.Receive() }()
		synctest.Wait()
		for _, id := range counted(0, 3*most) {
			returned.Publish(book(id))
		}
		leave()
		<-ended
		finished(t, program)
	})
}

// A method may tell of two things. Its stream ends when the last of both is out, and at once when something is missing in it.
func TestAMethodMayListenToTwoPublishers(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, goes := library(t), make(chan struct{})
		one, other := program.Publisher[back](), program.Publisher[back]()
		books := loops{does: func(ctx context.Context, to stream) error {
			var sends sync.Mutex
			var both sync.WaitGroup
			for _, all := range []iter.Seq[back]{one.All(ctx), other.All(ctx)} {
				both.Go(func() {
					for returned := range all {
						sends.Lock()
						_ = to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build())
						sends.Unlock()
						<-goes
					}
				})
			}
			both.Wait()
			return nil
		}}
		to := program.Nearby(component(t, program, books.component))
		type end struct {
			got []string
			why error
		}
		ends := make(chan end, 2)
		listens := func() {
			go func() {
				got, err := listensTo(t.Context(), to)
				ends <- end{got, err}
			}()
			synctest.Wait()
		}
		listens()
		other.Publish(book("first"))
		for _, id := range counted(0, most) {
			one.Publish(book(id))
		}
		one.Publish(book("too many"))
		other.Publish(book("not any more"))
		close(goes)
		if said := <-ends; connect.CodeOf(said.why) != connect.CodeResourceExhausted || slices.Contains(said.got, "too many") {
			t.Errorf("whoever is too slow gets %s and then %v", short(said.got), said.why)
		}
		listens()
		one.Publish(book("one"))
		for _, id := range counted(1, 100) {
			other.Publish(book(id))
		}
		finished(t, program)
		said := <-ends
		if refused(t, said.why, "unavailable: The program stops. Ask again."); len(said.got) != 101 {
			t.Errorf("whoever listens when the program stops gets %s", short(said.got))
		}
	})
}

// A method that listens no more, and goes on by itself, does not hold up the end of the program.
func TestAMethodMayStopToListen(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, returned := loops{}, program.Publisher[back]()
		books.does = func(ctx context.Context, _ stream) error {
			for range returned.All(ctx) {
				break
			}
			<-ctx.Done()
			return ctx.Err()
		}
		to, ended := program.Nearby(component(t, program, books.component)), make(chan error, 1)
		ctx, leave := context.WithCancel(t.Context())
		go func() {
			_, err := listensTo(ctx, to)
			ended <- err
		}()
		synctest.Wait()
		returned.Publish(book("one"))
		synctest.Wait()
		begun := time.Now()
		finished(t, program)
		if took := time.Since(begun); took > time.Second {
			t.Errorf("it ends after %s", took)
		}
		leave()
		refused(t, <-ended, "unavailable: The program stops. Ask again.")
	})
}

// Two copies may be asked at the same moment, and connect-go writes into what the context has for a call.
func TestEachQuestionOfASubscriptionHasHeadersOfItsOwn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, came := library(t), make(chan string, 10)
		books := loops{does: func(ctx context.Context, _ stream) error {
			info, _ := connect.CallInfoForServerContext(ctx)
			came <- info.RequestHeader().Get("Shelf")
			return connect.NewError(connect.CodeUnavailable, "Not yet.")
		}}
		asks := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, books.component))).WatchReturns
		ctx, info := connect.NewClientContext(t.Context())
		info.RequestHeader().Set("Shelf", "3")
		known := map[*connect.CallInfo]bool{}
		go func() {
			_ = program.Subscribe(ctx, func(ctx context.Context, question *booksv1.WatchReturnsRequest) (read, error) {
				its, _ := connect.CallInfoForClientContext(ctx)
				known[its] = true
				return asks(ctx, question)
			}, &booksv1.WatchReturnsRequest{}, (&inbox{}).receive)
		}()
		for range 3 {
			if said := <-came; said != "3" {
				t.Errorf("a question comes with %q", said)
			}
		}
		synctest.Wait()
		if len(known) != 3 || known[info] {
			t.Errorf("3 questions have %d headers", len(known))
		}
		finished(t, program)
	})
}

// A client that the program has not made knows neither the copies of the neighbour nor the extensions.
func TestNobodySubscribesWithAClientOfSomebodyElse(t *testing.T) {
	t.Parallel()
	there, here := answers(t, "127.0.0.1:0", library(t)), library(t)
	for name, address := range map[string]string{"somebody answers": there.address, "nobody does": "127.0.0.1:1"} {
		client := connect.NewClient(connecthttp.NewTransport(http.DefaultClient, "http://"+address))
		said := make(chan error, 1)
		go func() { said <- watches(t.Context(), here, client, (&inbox{}).receive) }()
		select {
		case err := <-said:
			refused(t, err, "failed_precondition: Whoever subscribes needs a client that Nearby or At of a program has given.")
		case <-time.After(5 * time.Second):
			t.Errorf("%s: it does not come back", name)
		}
	}
	finished(t, here)
}

// A neighbour that takes the question and says nothing is asked again when the time of a call is over.
func TestANeighbourThatDoesNotBeginIsAskedAgain(t *testing.T) {
	t.Parallel()
	network, err := new(net.ListenConfig).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = network.Close() })
	var asked atomic.Int64
	go func() {
		for {
			if _, err := network.Accept(); err != nil {
				return
			}
			asked.Add(1)
		}
	}()
	program := library(t, unisono.WithTimeForACall(time.Second, time.Second))
	subscribed(t, program, wayTo(t, program, network.Addr().String()), (&inbox{}).receive)
	awaited(t, "the second question", func() bool { return asked.Load() == 2 })
	finished(t, program)
}

// A program is away for a while, and another one comes to its address.
func TestANeighbourThatComesBackIsHeardAgain(t *testing.T) {
	t.Parallel()
	first, here := answers(t, ofItsOwn(t), library(t)), library(t)
	t.Cleanup(func() { finished(t, here) })
	kept := map[string]*inbox{}
	for how, ways := range byNetwork() {
		its := &inbox{}
		kept[how] = its
		subscribed(t, here, wayTo(t, here, first.address, ways...), func(ctx context.Context, one told) error { return its.receive(ctx, one) })
	}
	awaited(t, "the beginning", func() bool { return first.listen.Load() == 3 })
	first.returned.Publish(book("before"))
	first.stop()
	time.Sleep(4 * time.Second)
	// That it has stopped, and that nobody is there, which each system says in its own words. However often that is so, once
	// is enough.
	stopped, away := 0, 0
	said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe", "address": "127.0.0.1", "code": "unavailable"})
	for _, line := range said {
		if line["why"] == "" {
			stopped++
		} else if strings.Contains(line["why"], "refused") {
			away++
		}
	}
	if stopped != 3 || away != 3 || len(said) != 6 {
		t.Errorf("the log says %v", said)
	}
	second := answers(t, first.address, library(t))
	awaited(t, "the beginning", func() bool { return second.listen.Load() == 3 })
	second.returned.Publish(book("after"))
	for how, its := range kept {
		awaited(t, "the message", func() bool { return len(its.all()) == 2 })
		its.has(t, how, "before", "after")
	}
}

// known is the server of names of all tests.
var known namesOfCopies

// namesOfCopies is a server of names that knows one, with these addresses.
type namesOfCopies struct {
	mu  sync.Mutex
	now []string
}

func (n *namesOfCopies) are(now ...string) {
	n.mu.Lock()
	defer n.mu.Unlock()
	n.now = now
}

func (n *namesOfCopies) answer(asked dnsmessage.Message) dnsmessage.Message {
	n.mu.Lock()
	defer n.mu.Unlock()
	asked.Response, asked.Authoritative, asked.Additionals = true, true, nil
	header := dnsmessage.ResourceHeader{Name: asked.Questions[0].Name, Type: asked.Questions[0].Type, Class: dnsmessage.ClassINET}
	for _, one := range n.now {
		own := dnsmessage.Resource{Header: header, Body: &dnsmessage.AResource{A: [4]byte(net.ParseIP(one).To4())}}
		if header.Type == dnsmessage.TypeAAAA {
			// Each copy has one of each kind, and nobody answers there.
			own.Body = &dnsmessage.AAAAResource{AAAA: [16]byte(net.ParseIP("::1").To16())}
		}
		asked.Answers = append(asked.Answers, own)
	}
	return asked
}

// serve lets all tests ask it. They call everybody else by their address.
func (n *namesOfCopies) serve() {
	at, err := new(net.ListenConfig).ListenPacket(context.Background(), "udp", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	net.DefaultResolver = &net.Resolver{PreferGo: true, Dial: func(ctx context.Context, _, _ string) (net.Conn, error) {
		return new(net.Dialer).DialContext(ctx, "udp", at.LocalAddr().String())
	}}
	go func() {
		buffer := make([]byte, 1500)
		for {
			size, from, err := at.ReadFrom(buffer)
			if err != nil {
				return
			}
			var asked dnsmessage.Message
			if asked.Unpack(buffer[:size]) != nil {
				continue
			}
			answer := n.answer(asked)
			if said, err := answer.Pack(); err == nil {
				_, _ = at.WriteTo(said, from)
			}
		}
	}()
}

// Every copy of a neighbour is heard, one that comes later too, and one that goes is asked for no more.
func TestEveryCopyOfANeighbourIsHeard(t *testing.T) {
	t.Parallel()
	if runtime.GOOS == "darwin" {
		t.Skip("macOS answers at 127.0.0.1 alone, and each copy needs an address of its own")
	}
	first := answers(t, "127.0.0.1:0", library(t))
	_, port, _ := net.SplitHostPort(first.address)
	second := answers(t, "127.0.0.2:"+port, library(t))
	known.are("127.0.0.1", "127.0.0.2")
	here := library(t)
	t.Cleanup(func() { finished(t, here) })
	kept := map[string]*inbox{}
	for how, ways := range byNetwork() {
		its := &inbox{}
		kept[how] = its
		subscribed(t, here, wayTo(t, here, "copies.test:"+port, ways...), func(ctx context.Context, one told) error { return its.receive(ctx, one) })
	}
	awaited(t, "two copies", func() bool { return first.listen.Load() == 3 && second.listen.Load() == 3 })
	third := answers(t, "127.0.0.3:"+port, library(t))
	known.are("127.0.0.1", "127.0.0.2", "127.0.0.3")
	awaited(t, "the third copy", func() bool { return third.listen.Load() == 3 })
	for which, one := range []far{first, second, third} {
		if many := one.listen.Load(); many != 3 {
			t.Errorf("copy %d is asked %d times in 3 ways", which, many)
		}
		one.returned.Publish(book(strconv.Itoa(which)))
		for _, its := range kept {
			awaited(t, "the message", func() bool { return len(its.all()) == which+1 })
		}
	}
	// One that has lost its name still has something to say.
	known.are("127.0.0.1", "127.0.0.3")
	time.Sleep(6 * time.Second)
	second.returned.Publish(book("the last"))
	second.stop()
	for how, its := range kept {
		awaited(t, "the last message", func() bool { return len(its.all()) == 4 })
		its.has(t, how, "0", "1", "2", "the last")
	}
	// It is asked for again only when its name is back.
	time.Sleep(6 * time.Second)
	back := answers(t, second.address, library(t))
	time.Sleep(2 * time.Second)
	if back.listen.Load() != 0 {
		t.Error("it is asked at an address that it has no more")
	}
	known.are("127.0.0.1", "127.0.0.2", "127.0.0.3")
	awaited(t, "the second copy", func() bool { return back.listen.Load() == 3 })
	asked := map[string]int{}
	for _, line := range saysOf(t, map[string]string{"msg": "a neighbour is asked"}) {
		asked[line["address"]]++
	}
	if !maps.Equal(asked, map[string]int{"127.0.0.1": 3, "127.0.0.2": 6, "127.0.0.3": 3}) {
		t.Errorf("the log says %v", asked)
	}
}

// Streams have places of their own, and take none of the calls.
func TestAProgramHasAThousandStreams(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithCallsAtOnce(1))
		books := newShelf(program)
		routes, err := program.Open(component(t, program, books.component))
		if err != nil {
			t.Fatal(err)
		}
		ctx, leave := context.WithCancel(t.Context())
		asks := func() *answerOfTests {
			request, _ := http.NewRequestWithContext(ctx, http.MethodPost, watchReturns, strings.NewReader("\x00\x00\x00\x00\x02{}"))
			request.Header.Set("Content-Type", "application/connect+json")
			answer := &answerOfTests{header: http.Header{}}
			go routes.ServeHTTP(answer, request)
			return answer
		}
		for range 1000 {
			asks()
		}
		synctest.Wait()
		if many := books.listen.Load(); many != 1000 {
			t.Fatalf("%d listen", many)
		}
		one := asks()
		synctest.Wait()
		if said := one.said(); !strings.Contains(said, `"unavailable"`) || !strings.Contains(said, "The program answers as many streams as it can.") {
			t.Errorf("one more hears %q", said)
		}
		request, _ := http.NewRequestWithContext(t.Context(), http.MethodPost, getBook, strings.NewReader(`{"id":"a-book"}`))
		request.Header.Set("Content-Type", "application/json")
		call := &answerOfTests{header: http.Header{}}
		routes.ServeHTTP(call, request)
		if said := call.said(); !strings.Contains(said, "A title") {
			t.Errorf("a call hears %q", said)
		}
		leave()
		synctest.Wait()
		finished(t, program)
	})
}

// answerOfTests keeps what is written.
type answerOfTests struct {
	header http.Header
	mu     sync.Mutex
	text   []byte
}

func (a *answerOfTests) Header() http.Header { return a.header }
func (*answerOfTests) WriteHeader(int)       {}
func (*answerOfTests) Flush()                {}

func (a *answerOfTests) Write(part []byte) (int, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.text = append(a.text, part...)
	return len(part), nil
}

func (a *answerOfTests) said() string {
	a.mu.Lock()
	defer a.mu.Unlock()
	return string(a.text)
}

func TestFinishSaysWhatIsLeft(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := near(t, program)
		subscribed(t, program, to, func(context.Context, told) error { time.Sleep(time.Second); return nil })
		for _, id := range counted(1, 3) {
			books.returned.Publish(book(id))
		}
		ctx, end := context.WithTimeout(t.Context(), 1500*time.Millisecond)
		defer end()
		err := program.Finish(ctx)
		refused(t, err, "3 calls and messages are not done, and 1 streams go on: context deadline exceeded")
		if !errors.Is(err, context.DeadlineExceeded) {
			t.Error("it is not the error of the context")
		}
	})
}

// quiet is a listener of the network to whom nobody comes.
type quiet struct{ closed chan struct{} }

func (q quiet) Accept() (net.Conn, error) { <-q.closed; return nil, net.ErrClosed }
func (q quiet) Close() error              { close(q.closed); return nil }
func (q quiet) Addr() net.Addr            { return &net.TCPAddr{} }

// answering lets the program answer at one more address, and gives what ends that.
func answering(t *testing.T, program *unisono.Program) (end func()) {
	t.Helper()
	ctx, stop := context.WithCancel(t.Context())
	ended := make(chan struct{})
	go func() {
		defer close(ended)
		if err := program.Serve(ctx, quiet{make(chan struct{})}, http.NewServeMux()); err != nil {
			t.Error(err)
		}
	}()
	return func() { stop(); <-ended }
}

// inMemory is a listener to whom one connection comes, through memory.
type inMemory struct {
	quiet

	comes chan net.Conn
}

func (i inMemory) Accept() (net.Conn, error) {
	select {
	case one := <-i.comes:
		return one, nil
	case <-i.closed:
		return nil, net.ErrClosed
	}
}

// First the calls end, and then the subscribers do what was published, also by one of them.
func TestAProgramThatStopsDoesWhatWasPublished(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		first, second := newShelf(program), newShelf(program)
		toFirst, toSecond := program.Nearby(component(t, program, first.component)), program.Nearby(component(t, program, second.component))
		last, kept := &inbox{}, &inbox{does: func(ctx context.Context, id string) error {
			time.Sleep(time.Second)
			second.returned.Publish(book(id))
			return ctx.Err()
		}}
		// The last of the chain has subscribed first.
		subscribed(t, program, toSecond, func(ctx context.Context, one told) error {
			time.Sleep(2 * time.Second)
			// It may call a neighbour meanwhile.
			_, err := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, newSlow().component))).GetBook(ctx, wanted("a-book"))
			return errors.Join(err, last.receive(ctx, one))
		})
		subscribed(t, program, toFirst, kept.receive)
		end := answering(t, program)
		go func() { _, _ = booksv1.NewBooksServiceClient(toFirst).GetBook(t.Context(), wanted("one")) }()
		synctest.Wait()
		begun := time.Now()
		end()
		if took := time.Since(begun); took < 12*time.Second || took > 13*time.Second {
			t.Errorf("it ends after %s", took)
		}
		kept.has(t, "the first", "one", "one", "one", "one", "one")
		last.has(t, "the second", "one", "one", "one", "one", "one")
	})
}

func TestAProgramThatStopsWaitsForSubscribersNoLongerThanItsTime(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeToFinish(5*time.Second))
		books := newShelf(program)
		kept := &inbox{does: func(context.Context, string) error { time.Sleep(2 * time.Second); return nil }}
		subscribed(t, program, program.Nearby(component(t, program, books.component)), kept.receive)
		end := answering(t, program)
		for _, id := range counted(1, 77) {
			books.returned.Publish(book(id))
		}
		begun := time.Now()
		end()
		if took := time.Since(begun); took != 5*time.Second {
			t.Errorf("it ends after %s", took)
		}
		if said := logged.lines(t, map[string]string{
			"level": "WARN", "part": "unisono/serve", "msg": "the program did not finish in time",
			"why": "76 calls and messages are not done, and 1 streams go on: context deadline exceeded",
		}); len(said) != 1 {
			t.Errorf("the log says %v", said)
		}
		// What is left is not done any more.
		pass(time.Hour)
		kept.has(t, "it", "1", "2", "3")
	})
}

// As long as the program answers at another address, its subscribers go on, and nobody waits for them.
func TestOnlyTheLastAddressWaitsForTheSubscribers(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := near(t, program)
		kept := &inbox{does: func(context.Context, string) error { time.Sleep(10 * time.Second); return nil }}
		subscribed(t, program, to, kept.receive)
		first, last := answering(t, program), answering(t, program)
		synctest.Wait()
		books.returned.Publish(book("one"))
		for which, one := range []struct {
			end   func()
			takes time.Duration
		}{{first, 0}, {last, 10 * time.Second}} {
			begun := time.Now()
			one.end()
			if took := time.Since(begun).Round(time.Second); took != one.takes {
				t.Errorf("%d: it ends after %s", which, took)
			}
		}
	})
}

// A handler of the application's own publishes when all addresses were told to stop already, and the one at which it is
// was the first of them. Its caller may have gone meanwhile: over HTTP/2 the connection ends then, and the handler does not.
func TestTheAddressThatEndsLastWaitsForTheSubscribers(t *testing.T) {
	t.Parallel()
	for name, goes := range map[string]bool{"the caller waits": false, "the caller has gone": true} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				program := library(t)
				books, to := near(t, program)
				done := &inbox{}
				subscribed(t, program, to, func(ctx context.Context, one told) error {
					time.Sleep(time.Second)
					return done.receive(ctx, one)
				})
				ctx, stop := context.WithCancel(t.Context())
				nearEnd, farEnd := net.Pipe()
				listener := inMemory{quiet{make(chan struct{})}, make(chan net.Conn, 1)}
				listener.comes <- farEnd
				served := make(chan error)
				go func() {
					served <- program.Serve(ctx, listener, http.HandlerFunc(func(http.ResponseWriter, *http.Request) {
						time.Sleep(time.Second)
						books.returned.Publish(book("one"))
					}))
				}()
				end := answering(t, program)
				protocols := &http.Protocols{}
				protocols.SetUnencryptedHTTP2(true)
				caller := &http.Transport{Protocols: protocols, DialContext: func(context.Context, string, string) (net.Conn, error) { return nearEnd, nil }}
				go func() {
					request, _ := http.NewRequestWithContext(t.Context(), http.MethodGet, "http://library/", http.NoBody)
					if answer, err := caller.RoundTrip(request); err == nil {
						_ = answer.Body.Close()
					}
				}()
				synctest.Wait()
				if goes {
					_ = nearEnd.Close()
				}
				stop()
				synctest.Wait()
				end()
				if err := <-served; err != nil {
					t.Error(err)
				}
				caller.CloseIdleConnections()
				done.has(t, "the subscriber", "one")
			})
		})
	}
}

// A program with a server of its own ends the streams in the same way.
func TestAServerOfTheApplicationEndsTheStreams(t *testing.T) {
	t.Parallel()
	program, here, kept := library(t), library(t), &inbox{}
	books := newShelf(program)
	routes, err := program.Open(component(t, program, books.component))
	if err != nil {
		t.Fatal(err)
	}
	network, err := new(net.ListenConfig).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	server := &http.Server{Handler: routes, ReadHeaderTimeout: time.Minute}
	server.RegisterOnShutdown(func() { finished(t, program) })
	go func() { _ = server.Serve(network) }()
	t.Cleanup(func() { finished(t, here) })
	subscribed(t, here, wayTo(t, here, network.Addr().String()), kept.receive)
	awaited(t, "the beginning", func() bool { return books.listen.Load() == 1 })
	for _, id := range counted(1, 100) {
		books.returned.Publish(book(id))
	}
	ctx, end := context.WithTimeout(t.Context(), 10*time.Second)
	defer end()
	if err := server.Shutdown(ctx); err != nil {
		t.Error(err)
	}
	awaited(t, "the last message", func() bool { return len(kept.all()) == 100 })
}

// followsData writes down what it hears of a delivery.
type followsData struct {
	unisono.BaseExtension

	name   string
	seen   *seen
	breaks bool
}

type noteKey struct{}

func (n followsData) FollowDelivery(ctx context.Context, delivery *unisono.Delivery) (context.Context, func(unisono.End)) {
	before, _ := ctx.Value(noteKey{}).(string)
	n.seen.note(fmt.Sprintf("%s begins %s for %t", before+n.name, delivery.Data, strings.Contains(delivery.Subscriber, "unisono_test.(*inbox).receive")))
	// What it changes here nobody else sees, neither the next extension nor the next message.
	*delivery = unisono.Delivery{Data: "another"}
	if n.breaks {
		panic(private)
	}
	return context.WithValue(ctx, noteKey{}, before+n.name), func(how unisono.End) { n.seen.note(n.name + " ends " + how.Code()) }
}

func TestExtensionsFollowADelivery(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		noted := &seen{}
		// One that breaks keeps the data from nobody: they come only once.
		program := around(t, followsData{name: "a", seen: noted}, followsData{name: "b", seen: noted, breaks: true}, followsData{name: "c", seen: noted})
		books, to := near(t, program)
		kept := &inbox{does: func(ctx context.Context, id string) error {
			noted.note(fmt.Sprint("the work in ", ctx.Value(noteKey{})))
			return stumbles(ctx, id)
		}}
		subscribed(t, program, to, kept.receive)
		for id, code := range map[string]string{"one": "ok", "error": "unknown", "code": "unavailable", "panic": "internal"} {
			books.returned.Publish(book(id))
			synctest.Wait()
			expect(t, noted.all(t, 1), "a begins library.books.v1.WatchReturnsResponse for true", "ab begins library.books.v1.WatchReturnsResponse for true",
				"ac begins library.books.v1.WatchReturnsResponse for true", "the work in ac", "c ends "+code, "a ends "+code)
		}
	})
}

func expect(t *testing.T, seen []string, expected ...string) {
	t.Helper()
	if !slices.Equal(seen, expected) {
		t.Errorf("expected: %q\nseen:     %q", expected, seen)
	}
}
