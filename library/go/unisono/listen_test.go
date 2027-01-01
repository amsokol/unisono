package unisono_test

import (
	"context"
	"errors"
	"fmt"
	"net"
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
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// A component that hears the events of another one. The time in these tests is that of testing/synctest: it goes on at
// once when nobody has anything to do.

const listDecisions = "/library.books.v1.OrdersService/ListOrderDecisions"

type (
	question = booksv1.ListOrderDecisionsRequest
	news     = booksv1.ListOrderDecisionsResponse
	listener = unisono.Listener[*question, *news]
)

// decided is a source. Its events have the numbers from 1, and the mark is the number of the last one.
type decided struct {
	booksv1.UnimplementedOrdersServiceHandler

	mu sync.Mutex
	// It has forgotten all up to one, and there are so many.
	forgotten, last int
	// seen are the questions: the mark, the limit, and after how long.
	seen  []string
	begun time.Time
	// says refuses a question.
	says func(ctx context.Context, asked *question) error
}

func (d *decided) component(server *connect.Server) { booksv1.RegisterOrdersServiceHandler(server, d) }

func (d *decided) add(many int) {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.last += many
}

func (d *decided) forget() {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.forgotten = d.last
}

// asked gives the questions since the last time.
func (d *decided) asked() []string {
	d.mu.Lock()
	defer d.mu.Unlock()
	seen := d.seen
	d.seen = nil
	return seen
}

func (d *decided) ListOrderDecisions(ctx context.Context, asked *question) (*news, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.begun.IsZero() {
		d.begun = time.Now()
	}
	d.seen = append(d.seen, fmt.Sprintf("%s+%d at %s", asked.GetAfter(), asked.GetLimit(), time.Since(d.begun)))
	if d.says != nil {
		if err := d.says(ctx, asked); err != nil {
			return nil, err
		}
	}
	mark := d.last
	var events []*booksv1.OrderDecision
	if asked.HasAfter() {
		after, err := strconv.Atoi(asked.GetAfter())
		if err != nil || after < d.forgotten || after > d.last {
			return nil, connect.NewError(connect.CodeOutOfRange, "It is not known what came after this mark.")
		}
		for mark = after; mark < d.last && len(events) < int(asked.GetLimit()); {
			mark++
			if asked.HasOrderId() && asked.GetOrderId() != fmt.Sprint("order-", mark) {
				continue
			}
			state := booksv1.OrderState_ORDER_STATE_APPROVED
			events = append(events, booksv1.OrderDecision_builder{
				EventId: new(strconv.Itoa(mark)), HappenedAt: timestamppb.New(time.Unix(0, 0)),
				Order: booksv1.Order_builder{OrderId: new(fmt.Sprint("order-", mark)), Title: new(private), State: &state}.Build(),
			}.Build())
		}
	}
	return booksv1.ListOrderDecisionsResponse_builder{Events: events, Mark: new(strconv.Itoa(mark))}.Build(), nil
}

// kept is what a listener keeps: its mark, and the work that it has done.
type kept struct {
	mu   sync.Mutex
	mark string
	done []string
	// begins are the marks, old and new, with which it has begun.
	begins []string
	// fails breaks the work for an event.
	fails func(ctx context.Context, event string) error
}

func (k *kept) listener() listener {
	return listener{Mark: k.marked, Heard: k.heard, Begin: k.begin}
}

func (k *kept) marked(context.Context) (string, error) {
	k.mu.Lock()
	defer k.mu.Unlock()
	return k.mark, nil
}

func (k *kept) heard(ctx context.Context, after string, news *news) (bool, error) {
	var done []string
	for _, event := range news.GetEvents() {
		if k.fails != nil {
			if err := k.fails(ctx, event.GetEventId()); err != nil {
				return false, err
			}
		}
		done = append(done, event.GetEventId())
	}
	k.mu.Lock()
	defer k.mu.Unlock()
	if k.mark != after {
		return false, nil
	}
	k.mark, k.done = news.GetMark(), append(k.done, done...)
	return true, nil
}

func (k *kept) begin(_ context.Context, after, mark string) (bool, error) {
	k.mu.Lock()
	defer k.mu.Unlock()
	if k.mark != after {
		return false, nil
	}
	k.mark, k.begins = mark, append(k.begins, after+" to "+mark)
	return true, nil
}

// has compares the work that is done, in its order.
func (k *kept) has(t *testing.T, from, to int) {
	t.Helper()
	k.mu.Lock()
	defer k.mu.Unlock()
	var expected []string
	for event := from; event <= to; event++ {
		expected = append(expected, strconv.Itoa(event))
	}
	if !slices.Equal(k.done, expected) {
		t.Errorf("expected from %d to %d, and done is %q", from, to, k.done)
	}
}

// sourceOf gives the way to such a source in the same program.
func sourceOf(t *testing.T, program *unisono.Program, source *decided) booksv1.OrdersServiceClient {
	t.Helper()
	return booksv1.NewOrdersServiceClient(program.Nearby(component(t, program, source.component)))
}

// listening lets one hear beside the test, and gives what ends it and what it has said then.
func listening(t *testing.T, program *unisono.Program, source *decided, one listener) (end func() error) {
	t.Helper()
	asks := sourceOf(t, program, source).ListOrderDecisions
	ctx, stop := context.WithCancel(t.Context())
	said := make(chan error, 1)
	go func() { said <- program.ListenUntil(ctx, unisono.Nobody, asks, one) }()
	return func() error {
		stop()
		return <-said
	}
}

// pass lets so much time go by, and all do what they have to do by then.
func pass(most time.Duration) {
	time.Sleep(most)
	synctest.Wait()
}

func ends(t *testing.T, end func() error) {
	t.Helper()
	if err := end(); err != nil {
		t.Errorf("a listener that is told to stop gives no error: %v", err)
	}
}

func expect(t *testing.T, seen []string, expected ...string) {
	t.Helper()
	if !slices.Equal(seen, expected) {
		t.Errorf("expected: %q\nseen:     %q", expected, seen)
	}
}

func TestAListenerBeginsWithTheMarkOfNowAndAsksAgainAndAgain(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 3}, &kept{}
		end := listening(t, library(t), source, kept.listener())
		pass(1500 * time.Millisecond)
		expect(t, kept.begins, " to 3")
		// As many as the contract allows, after the first one for the mark alone.
		expect(t, source.asked(), "+1 at 0s", "3+100 at 0s", "3+100 at 1s")
		source.add(250)
		pass(time.Second)
		// It waits only when there is no more.
		expect(t, source.asked(), "3+100 at 2s", "103+100 at 2s", "203+100 at 2s")
		kept.has(t, 4, 253)
		ends(t, end)
	})
}

func TestAListenerSaysWhichEventsHowManyAndHowOften(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{}, &kept{mark: "0"}
		one := kept.listener()
		one.Only, one.Limit, one.Every = booksv1.ListOrderDecisionsRequest_builder{OrderId: new("order-5")}.Build(), 2, time.Hour
		end := listening(t, library(t), source, one)
		synctest.Wait()
		source.add(7)
		pass(time.Hour)
		expect(t, source.asked(), "0+2 at 0s", "0+2 at 1h0m0s")
		kept.has(t, 5, 5)
		if kept.mark != "7" {
			t.Errorf("the mark goes on past what does not fit, and it is %s", kept.mark)
		}
		// It goes on also when nothing fits.
		source.add(2)
		pass(time.Hour)
		kept.has(t, 5, 5)
		if kept.mark != "9" {
			t.Errorf("the mark goes on without an event, and it is %s", kept.mark)
		}
		if one.Only.HasLimit() || one.Only.HasAfter() {
			t.Error("the message of the component has changed")
		}
		ends(t, end)
	})
}

// What comes before a bad event is done, and not done again with it.
func TestAnEventThatFailsLetsTheListenerStand(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 9}, &kept{mark: "0"}
		var isMended atomic.Bool
		kept.fails = func(_ context.Context, event string) error {
			if event != "6" || isMended.Load() {
				return nil
			}
			return errors.New(private)
		}
		end := listening(t, library(t), source, kept.listener())
		pass(4*time.Minute + 30*time.Second)
		kept.has(t, 1, 5)
		expect(
			t, source.asked(),
			"0+100 at 0s", "0+1 at 1s", "1+2 at 1s", "3+4 at 1s", "3+1 at 2s", "4+2 at 2s", "4+1 at 3s", "5+2 at 3s",
			"5+1 at 4s", "5+1 at 6s", "5+1 at 10s", "5+1 at 18s", "5+1 at 34s", "5+1 at 1m6s", "5+1 at 2m6s", "5+1 at 3m6s", "5+1 at 4m6s",
		)
		isMended.Store(true)
		pass(time.Minute)
		kept.has(t, 1, 9)
		said := logged.lines(t, map[string]string{"level": "ERROR", "part": "unisono/listen", "method": listDecisions, "types": "*errors.errorString"})
		if len(said) == 0 || said[0]["event"] != "order.decided" || !strings.Contains(said[0]["by"], "kept") {
			t.Errorf("the log says: %q", said)
		}
		ends(t, end)
	})
}

func TestAPanicOfAListenerIsAnErrorLikeAnyOther(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 1}, &kept{mark: "0"}
		times := 0
		kept.fails = func(context.Context, string) error {
			if times++; times < 3 {
				panic(private)
			}
			return nil
		}
		end := listening(t, library(t), source, kept.listener())
		pass(time.Minute)
		kept.has(t, 1, 1)
		if len(logged.lines(t, map[string]string{"part": "unisono/panic", "method": listDecisions})) < 2 {
			t.Error("the log does not say where it was")
		}
		ends(t, end)
	})
}

func TestTwoCopiesDoEachPieceOfWorkOnce(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{}, &kept{}
		kept.fails = func(context.Context, string) error { time.Sleep(time.Millisecond); return nil }
		program := library(t)
		one := kept.listener()
		one.Limit = 7
		first, second := listening(t, program, source, one), listening(t, program, source, one)
		synctest.Wait()
		expect(t, kept.begins, " to 0")
		for range 50 {
			source.add(9)
			pass(100 * time.Millisecond)
		}
		ends(t, first)
		source.add(50)
		pass(2 * time.Second)
		kept.has(t, 1, 500)
		ends(t, second)
	})
}

func TestAListenerBeginsAnewWhenTheNeighbourHasForgotten(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 5}, &kept{mark: "2"}
		source.forget()
		end := listening(t, library(t), source, kept.listener())
		synctest.Wait()
		expect(t, kept.begins, "2 to 5")
		source.add(1)
		pass(time.Second)
		kept.has(t, 6, 6)
		ends(t, end)
	})
}

// So it is when each copy of the source has a journal of its own, and knows no mark of the others.
func TestAListenerThatBeginsAgainAndAgainAsksLessAndLess(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{}, &kept{}
		var isOne atomic.Bool
		source.says = func(_ context.Context, asked *question) error {
			// Time stands still for whoever never rests, so it gets its answer one day.
			if !asked.HasAfter() || isOne.Load() || len(source.seen) > 1000 {
				return nil
			}
			// The mark of now is another one each time.
			source.last++
			return connect.NewError(connect.CodeOutOfRange, "It is a mark of somebody else.")
		}
		end := listening(t, library(t), source, kept.listener())
		pass(10 * time.Second)
		if many := len(source.asked()); many < 9 || many > 60 {
			t.Errorf("it has asked %d times at first", many)
		}
		pass(time.Hour)
		if many := len(source.asked()); many < 60 || many > 500 {
			t.Errorf("it has asked %d times in an hour", many)
		}
		// It hears again as soon as its mark is known, and the next time it begins anew at once.
		isOne.Store(true)
		pass(2 * time.Minute)
		source.add(1)
		pass(time.Second)
		if len(kept.done) != 1 {
			t.Errorf("it has heard %q", kept.done)
		}
		_ = source.asked()
		source.add(1)
		source.forget()
		pass(time.Second)
		if seen := source.asked(); len(seen) != 3 {
			t.Errorf("it has not begun anew at once: %q", seen)
		}
		ends(t, end)
	})
}

// Else it would do the same work for ever, as fast as it can.
func TestAMarkThatDoesNotMoveIsAskedForLessAndLess(t *testing.T) {
	t.Parallel()
	for what, moved := range map[string]bool{"it says that it has moved it": true, "it says that it has not": false} {
		for where, mark := range map[string]string{"at work": "0", "at the beginning": ""} {
			synctest.Test(t, func(t *testing.T) {
				source := &decided{last: 1}
				end := listening(t, library(t), source, listener{
					Mark:  func(context.Context) (string, error) { return mark, nil },
					Heard: func(context.Context, string, *news) (bool, error) { return moved, nil },
					Begin: func(context.Context, string, string) (bool, error) { return moved, nil },
				})
				pass(time.Hour)
				if many := len(source.asked()); many < 60 || many > 400 {
					t.Errorf("%s, %s: it has asked %d times in an hour", what, where, many)
				}
				ends(t, end)
			})
		}
	}
	if len(logged.lines(t, map[string]string{
		"level": "WARN", "part": "unisono/listen", "msg": "the mark does not move, though the listener has done its work there",
	})) == 0 {
		t.Error("the log says nothing of it")
	}
}

// Another copy may just be about to move it, and that is nothing to speak of.
func TestAMarkThatMovesSoonIsAskedForAtOnce(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 200}, &kept{mark: "0"}
		one, times := kept.listener(), 0
		one.Heard = func(ctx context.Context, after string, news *news) (bool, error) {
			if times++; times < 5 {
				return false, nil
			}
			return kept.heard(ctx, after, news)
		}
		end := listening(t, library(t), source, one)
		pass(900 * time.Millisecond)
		kept.has(t, 1, 200)
		for _, one := range source.asked() {
			if !strings.Contains(one, "+100 ") {
				t.Errorf("it is no failure, and it asked %s", one)
			}
		}
		ends(t, end)
	})
}

func TestAQuestionThatIsRefusedEndsTheListener(t *testing.T) {
	t.Parallel()
	for _, code := range []connect.Code{connect.CodeNotFound, connect.CodeInvalidArgument} {
		synctest.Test(t, func(t *testing.T) {
			source := &decided{says: func(context.Context, *question) error { return connect.NewError(code, private) }}
			for _, mark := range []string{"", "0"} {
				asks := sourceOf(t, library(t), source).ListOrderDecisions
				err := library(t).ListenUntil(t.Context(), unisono.Nobody, asks, (&kept{mark: mark}).listener())
				if connect.CodeOf(err) != code {
					t.Errorf("%s: %v", code, err)
				}
			}
		})
	}
}

// As when the programs are replaced, one after the other.
func TestAListenerWaitsForWhatMayComeBack(t *testing.T) {
	t.Parallel()
	for _, code := range []connect.Code{
		connect.CodeUnavailable, connect.CodePermissionDenied, connect.CodeUnauthenticated, connect.CodeUnimplemented, connect.CodeInternal,
		connect.CodeDeadlineExceeded,
	} {
		synctest.Test(t, func(t *testing.T) {
			var isBack atomic.Bool
			source, kept := &decided{last: 2, says: func(context.Context, *question) error {
				if isBack.Load() {
					return nil
				}
				return connect.NewError(code, "Not now.")
			}}, &kept{mark: "0"}
			end := listening(t, library(t), source, kept.listener())
			pass(20 * time.Second)
			if many := len(source.asked()); many != 5 {
				t.Errorf("%s: it has asked %d times", code, many)
			}
			isBack.Store(true)
			pass(time.Minute)
			kept.has(t, 1, 2)
			ends(t, end)
			if len(logged.lines(t, map[string]string{"level": "ERROR", "part": "unisono/listen", "code": code.String()})) < 5 {
				t.Errorf("%s: the log says nothing of it", code)
			}
		})
	}
}

// As when the contract of the listener is newer.
func TestANeighbourMayAllowFewerEvents(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		source, kept := &decided{last: 300, says: func(_ context.Context, asked *question) error {
			if asked.GetLimit() > 30 {
				return connect.NewError(connect.CodeInvalidArgument, "So many are not given.")
			}
			return nil
		}}, &kept{mark: "0"}
		end := listening(t, library(t), source, kept.listener())
		synctest.Wait()
		kept.has(t, 1, 300)
		if many := len(source.asked()); many > 40 {
			t.Errorf("it has asked %d times", many)
		}
		ends(t, end)
	})
}

type organisationKey struct{}

// signed is a name in which a program calls.
type signed string

type signedKey struct{}

func (s signed) During(ctx context.Context) context.Context {
	return context.WithValue(ctx, signedKey{}, s)
}

// sends gives the name to the neighbour, and the organisation too.
type sends struct{ unisono.BaseExtension }

func (sends) Send(ctx context.Context, header *connect.Header) error {
	header.Set("Name", fmt.Sprint(ctx.Value(signedKey{}), " for ", ctx.Value(organisationKey{})))
	return nil
}

func TestWhatStandsAroundAListenerIsThereForAllOfIt(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := around(t, sends{})
		var mu sync.Mutex
		where := map[string]bool{}
		note := func(what string, ctx context.Context) {
			mu.Lock()
			defer mu.Unlock()
			where[fmt.Sprint(what, " of ", ctx.Value(signedKey{}), " for ", ctx.Value(organisationKey{}))] = true
		}
		source := &decided{says: func(ctx context.Context, _ *question) error {
			info, _ := connect.CallInfoForServerContext(ctx)
			mu.Lock()
			defer mu.Unlock()
			where["the question of "+info.RequestHeader().Get("Name")] = true
			return nil
		}}
		asks := sourceOf(t, program, source).ListOrderDecisions
		var all sync.WaitGroup
		ctx, stop := context.WithCancel(t.Context())
		for _, organisation := range []string{"one", "two"} {
			kept := &kept{}
			all.Go(func() {
				_ = program.ListenUntil(context.WithValue(ctx, organisationKey{}, organisation), signed("me"), asks, listener{
					Mark: func(ctx context.Context) (string, error) { note("the mark", ctx); return kept.marked(ctx) },
					Heard: func(ctx context.Context, after string, news *news) (bool, error) {
						note("the work", ctx)
						return kept.heard(ctx, after, news)
					},
					Begin: func(ctx context.Context, after, mark string) (bool, error) {
						note("the beginning", ctx)
						return kept.begin(ctx, after, mark)
					},
				})
			})
		}
		synctest.Wait()
		source.add(1)
		pass(time.Second)
		stop()
		all.Wait()
		for _, what := range []string{"the question", "the mark", "the work", "the beginning"} {
			for _, organisation := range []string{"one", "two"} {
				if one := what + " of me for " + organisation; !where[one] {
					t.Errorf("missing: %s", one)
				}
				delete(where, what+" of me for "+organisation)
			}
		}
		if len(where) > 0 {
			t.Errorf("more: %v", where)
		}
	})
}

// Listeners come and go while the program runs, and none minds the others.
func TestAListenerThatEndsTouchesNoOther(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, source := library(t), &decided{}
		ending, failing, staying, coming := &kept{}, &kept{}, &kept{}, &kept{}
		failing.fails = func(context.Context, string) error { panic(private) }
		first, second, third := listening(t, program, source, ending.listener()), listening(t, program, source, failing.listener()), listening(t, program, source, staying.listener())
		synctest.Wait()
		ends(t, first)
		source.add(1)
		fourth := listening(t, program, source, coming.listener())
		pass(time.Second)
		source.add(1)
		pass(time.Second)
		ending.has(t, 1, 0)
		failing.has(t, 1, 0)
		staying.has(t, 1, 2)
		coming.has(t, 2, 2)
		ends(t, second)
		ends(t, third)
		ends(t, fourth)
	})
}

// quiet is a listener of the network to whom nobody comes.
type quiet struct{ closed chan struct{} }

func (q quiet) Accept() (net.Conn, error) { <-q.closed; return nil, net.ErrClosed }
func (q quiet) Close() error              { close(q.closed); return nil }
func (q quiet) Addr() net.Addr            { return &net.TCPAddr{} }

// answering lets the program answer, and gives what ends that.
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

func TestAListenerHearsForAsLongAsTheProgramAnswers(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, source, before, after := library(t), &decided{}, &kept{}, &kept{}
		asks := sourceOf(t, program, source).ListOrderDecisions
		if err := program.Listen(unisono.Nobody, asks, before.listener()); err != nil {
			t.Error(err)
		}
		pass(time.Minute)
		expect(t, source.asked())
		for round := range 2 {
			end := answering(t, program)
			synctest.Wait()
			if round == 0 {
				if err := program.Listen(unisono.Nobody, asks, after.listener()); err != nil {
					t.Error(err)
				}
				synctest.Wait()
			}
			source.add(1)
			pass(time.Second)
			end()
			_ = source.asked()
			pass(time.Minute)
			expect(t, source.asked())
			before.has(t, 1, round+1)
			after.has(t, 1, round+1)
		}
	})
}

// One address may go while another one stays, and the listeners hear on.
func TestOneAddressOfManyWaitsForNoListener(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, source, kept := library(t), &decided{}, &kept{}
		if err := program.Listen(unisono.Nobody, sourceOf(t, program, source).ListOrderDecisions, kept.listener()); err != nil {
			t.Error(err)
		}
		first, second := answering(t, program), answering(t, program)
		synctest.Wait()
		for _, end := range []func(){first, second} {
			source.add(1)
			pass(time.Second)
			begun := time.Now()
			end()
			if took := time.Since(begun); took > time.Second {
				t.Errorf("it has ended after %s", took)
			}
		}
		kept.has(t, 1, 2)
	})
}

func TestTheWorkOfAListenerIsDoneBeforeTheProgramEnds(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		for _, isShort := range []bool{true, false} {
			program, source, kept := library(t), &decided{last: 200}, &kept{mark: "0"}
			hasHeard, until := false, time.Duration(0)
			kept.fails = func(ctx context.Context, event string) error {
				if event != "1" {
					return nil
				}
				begun := time.Now()
				<-unisono.HungUp(ctx)
				hasHeard, until = ctx.Err() == nil, time.Since(begun)
				time.Sleep(10 * time.Second)
				return ctx.Err()
			}
			asks, said := sourceOf(t, program, source).ListOrderDecisions, make(chan error, 1)
			if isShort {
				said <- program.Listen(unisono.Nobody, asks, kept.listener())
			}
			end := answering(t, program)
			if !isShort {
				// Its own context does not end, and the program ends it all the same.
				go func() { said <- program.ListenUntil(t.Context(), unisono.Nobody, asks, kept.listener()) }()
			}
			pass(5 * time.Second)
			begun := time.Now()
			end()
			if took := time.Since(begun).Round(time.Second); !hasHeard || until != 5*time.Second || took != 10*time.Second {
				t.Errorf("short: %t, heard: %t after %s, the program has ended after %s", isShort, hasHeard, until, took)
			}
			kept.has(t, 1, 100)
			if err := <-said; err != nil {
				t.Error(err)
			}
			// And none begins when it has stopped.
			_ = source.asked()
			if err := program.ListenUntil(t.Context(), unisono.Nobody, asks, kept.listener()); err != nil {
				t.Error(err)
			}
			expect(t, source.asked())
		}
	})
}

func TestTheShortFormAsksAgainWhatWasRefused(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		source := &decided{says: func(context.Context, *question) error {
			return connect.NewError(connect.CodeNotFound, "No such order.")
		}}
		if err := program.Listen(unisono.Nobody, sourceOf(t, program, source).ListOrderDecisions, (&kept{}).listener()); err != nil {
			t.Error(err)
		}
		end := answering(t, program)
		pass(90 * time.Second)
		expect(t, source.asked(), "+1 at 0s", "+1 at 1m0s")
		end()
		if len(logged.lines(t, map[string]string{"level": "ERROR", "msg": "the neighbour refuses what the listener asks", "code": "not_found"})) == 0 {
			t.Error("the log says nothing of it")
		}
	})
}

func TestTheWorkOfAListenerHasAnEnd(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, source, kept := library(t, unisono.WithTimeForACall(time.Second, 5*time.Second)), &decided{last: 1}, &kept{mark: "0"}
		var took []time.Duration
		kept.fails = func(ctx context.Context, _ string) error {
			if len(took) == 1 {
				return nil
			}
			begun := time.Now()
			<-ctx.Done()
			took = append(took, time.Since(begun))
			return ctx.Err()
		}
		end := listening(t, program, source, kept.listener())
		pass(10 * time.Second)
		if !slices.Equal(took, []time.Duration{5 * time.Second}) {
			t.Errorf("it has taken %s", took)
		}
		kept.has(t, 1, 1)
		ends(t, end)
	})
}

// rounds notes each round and its end.
type rounds struct{ follows }

func (r rounds) FollowRound(ctx context.Context, round *unisono.Round) (context.Context, func(unisono.End)) {
	trace, _ := unisono.TraceOf(ctx)
	return ctx, r.end(fmt.Sprintf("%s %s %d", round.Method.Path, round.Event, len(trace.ID)))
}

func TestAnExtensionFollowsEachRoundOfAListener(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		noted := &seen{}
		program, source, kept := around(t, unisono.LogCalls(), rounds{follows{seen: noted}}), &decided{}, &kept{}
		kept.fails = func(context.Context, string) error { return errors.New("it does not work") }
		end := listening(t, program, source, kept.listener())
		synctest.Wait()
		source.add(1)
		pass(1500 * time.Millisecond)
		ends(t, end)
		call := []string{listDecisions + " ok", "here " + listDecisions + " ok"}
		round := listDecisions + " order.decided 32 "
		noted.expect(t, "the rounds", slices.Concat(call, []string{round + "ok"}, call, []string{round + "ok"}, call, []string{round + "unknown"})...)
	})
}

// What has begun the listener is over, or will be long before it.
func TestARoundBelongsToNoCall(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		var traces []string
		source := &decided{says: func(ctx context.Context, _ *question) error {
			info, _ := connect.CallInfoForServerContext(ctx)
			trace, _ := unisono.ReadTrace(info.RequestHeader())
			traces = append(traces, trace.ID)
			return nil
		}}
		program := around(t, unisono.LogCalls())
		asks := sourceOf(t, program, source).ListOrderDecisions
		header := connect.Header{}
		header.Set("traceparent", "00-"+strings.Repeat("a", 32)+"-"+strings.Repeat("b", 16)+"-01")
		call, _ := unisono.ReadTrace(&header)
		ctx, stop := context.WithCancel(unisono.WithTrace(t.Context(), call))
		said := make(chan error, 1)
		go func() { said <- program.ListenUntil(ctx, unisono.Nobody, asks, (&kept{mark: "0"}).listener()) }()
		pass(1500 * time.Millisecond)
		stop()
		if err := <-said; err != nil {
			t.Error(err)
		}
		if len(traces) != 2 || traces[0] == traces[1] || slices.Contains(traces, call.ID) || slices.Contains(traces, "") {
			t.Errorf("the numbers of the rounds are %q", traces)
		}
	})
}

func TestAListenerThatIsNotWhole(t *testing.T) {
	t.Parallel()
	program := library(t)
	asks := booksv1.NewOrdersServiceClient(nil).ListOrderDecisions
	whole := (&kept{}).listener()
	for expected, change := range map[string]func(*listener){
		"it needs all three, Mark, Heard and Begin":                          func(one *listener) { one.Begin = nil },
		"it takes 101 events at once, and the contract allows from 1 to 100": func(one *listener) { one.Limit = 101 },
		"it takes -1 events at once, and the contract allows from 1 to 100":  func(one *listener) { one.Limit = -1 },
		"it cannot wait for -1s":                                             func(one *listener) { one.Every = -time.Second },
		"Only says which events it wants, and not after or limit: those the program says itself": func(one *listener) {
			one.Only = booksv1.ListOrderDecisionsRequest_builder{Limit: proto.Int32(0)}.Build()
		},
	} {
		one := whole
		change(&one)
		refused(t, program.Listen(unisono.Nobody, asks, one), "the listener to "+listDecisions+": "+expected)
		refused(t, program.ListenUntil(t.Context(), unisono.Nobody, asks, one), "the listener to "+listDecisions+": "+expected)
	}
	refused(t, program.Listen(nil, asks, whole), "the listener to "+listDecisions+
		": it does not say in whose name it listens. When its neighbour answers strangers, that is unisono.Nobody")
	refused(t, program.Listen(unisono.Nobody, nil, whole), "the listener to "+listDecisions+": it has no method to ask")
	stranger, err := started(nil)
	if err != nil {
		t.Fatal(err)
	}
	refused(t, stranger.Listen(unisono.Nobody, asks, whole), "the program was given no contract with a method that takes "+
		"library.books.v1.ListOrderDecisionsRequest and gives library.books.v1.ListOrderDecisionsResponse")
}

// Only what is broken is loud: else nobody would look at the log any more.
func TestAListenerThatIsToldToStopSaysNoError(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		code   string
		source *decided
		work   error
	}{
		{"canceled", &decided{last: 1, says: func(ctx context.Context, _ *question) error { <-ctx.Done(); return ctx.Err() }}, nil},
		{"data_loss", &decided{last: 1}, connect.NewError(connect.CodeDataLoss, private)},
	} {
		synctest.Test(t, func(t *testing.T) {
			kept := &kept{mark: "0"}
			whole := kept.listener()
			whole.Heard = func(ctx context.Context, _ string, _ *news) (bool, error) {
				<-unisono.HungUp(ctx)
				return false, one.work
			}
			end := listening(t, library(t), one.source, whole)
			pass(time.Second)
			ends(t, end)
		})
		var said []map[string]string
		for _, line := range logged.lines(t, map[string]string{"level": "ERROR", "part": "unisono/listen", "code": one.code}) {
			if strings.Contains(line["by"], "ToldToStop") {
				said = append(said, line)
			}
		}
		if (len(said) > 0) != (one.work != nil) {
			t.Errorf("%s: the log says: %q", one.code, said)
		}
	}
}
