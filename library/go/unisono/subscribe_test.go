package unisono_test

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
	"weak"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// One component publishes, and another one of the same program has subscribed. The time is that of the test.

// most is how many messages a subscriber has in its queue, beside the one that it is at.
const most = 1000

type back = *booksv1.ReturnedBook

// book is one that comes back.
func book(id string) back {
	return booksv1.ReturnedBook_builder{EventId: &id, Book: booksv1.Book_builder{Id: &id, Title: proto.String(private)}.Build()}.Build()
}

// published gives a publisher of books in this program, and the way to whoever has it.
func published(t *testing.T, program *unisono.Program) (unisono.Publisher[back], *connect.Client) {
	t.Helper()
	publisher, err := program.Publisher[back]()
	if err != nil {
		t.Fatal(err)
	}
	return publisher, program.Nearby(component(t, program, newSlow().component))
}

func subscribed(t *testing.T, program *unisono.Program, to *connect.Client, receive func(context.Context, back) error) {
	t.Helper()
	if err := program.Subscribe(to, receive); err != nil {
		t.Fatal(err)
	}
}

// inbox keeps what a subscriber has got.
type inbox struct {
	mu   sync.Mutex
	got  []string
	does func(ctx context.Context, id string) error
}

func (i *inbox) receive(ctx context.Context, returned back) error {
	i.mu.Lock()
	i.got = append(i.got, returned.GetEventId())
	i.mu.Unlock()
	if i.does == nil {
		return nil
	}
	return i.does(ctx, returned.GetEventId())
}

// has looks at all that came since the last time.
func (i *inbox) has(t *testing.T, whose string, expected ...string) {
	t.Helper()
	i.mu.Lock()
	defer i.mu.Unlock()
	if !slices.Equal(i.got, expected) {
		t.Errorf("%s: expected %q and got %q", whose, expected, i.got)
	}
	i.got = nil
}

// counted gives the numbers from the first to the last.
func counted(first, last int) (all []string) {
	for one := first; one <= last; one++ {
		all = append(all, strconv.Itoa(one))
	}
	return all
}

// saysOf gives the lines of the log about the subscribers of this test.
func saysOf(t *testing.T, has map[string]string) []map[string]string {
	t.Helper()
	return slices.DeleteFunc(logged.lines(t, has), func(line map[string]string) bool {
		return !strings.Contains(line["subscriber"], t.Name()+".")
	})
}

func TestASubscriberGetsTheVeryDataThatWerePublished(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		var got atomic.Int64
		for range 2 {
			subscribed(t, program, to, func(_ context.Context, returned back) error {
				if !proto.Equal(returned, book("one")) {
					t.Errorf("it got %v", returned)
				}
				got.Add(1)
				// What it does with its own is nobody else's business.
				returned.GetBook().SetTitle("another title")
				return nil
			})
		}
		one := book("one")
		publisher.Publish(t.Context(), one)
		one.SetEventId("another number")
		synctest.Wait()
		if got.Load() != 2 || one.GetBook().GetTitle() != private {
			t.Errorf("%d got it, and the title is %q now", got.Load(), one.GetBook().GetTitle())
		}
	})
}

// A message without any field is one too: the library looks at nothing in it.
func TestDataNeedNoField(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{}
		subscribed(t, program, to, kept.receive)
		publisher.Publish(t.Context(), &booksv1.ReturnedBook{})
		synctest.Wait()
		kept.has(t, "it", "")
	})
}

func TestASlowSubscriberHoldsNobodyUp(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		quick, slow := &inbox{}, &inbox{does: func(context.Context, string) error { time.Sleep(time.Second); return nil }}
		subscribed(t, program, to, slow.receive)
		subscribed(t, program, to, quick.receive)
		begun := time.Now()
		for _, id := range counted(1, 20) {
			publisher.Publish(t.Context(), book(id))
		}
		if took := time.Since(begun); took > 0 {
			t.Errorf("whoever publishes waits for %s", took)
		}
		synctest.Wait()
		quick.has(t, "the quick one", counted(1, 20)...)
		slow.has(t, "the slow one", "1")
		pass(time.Minute)
		slow.has(t, "the slow one", counted(2, 20)...)
	})
}

// It is slow, and has a place again within the second that whoever publishes waits.
func TestNothingIsLostWhenAQueueIsFull(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		quick, slow := &inbox{}, &inbox{does: func(context.Context, string) error { time.Sleep(900 * time.Millisecond); return nil }}
		subscribed(t, program, to, slow.receive)
		subscribed(t, program, to, quick.receive)
		go func() {
			for _, id := range counted(1, most+100) {
				publisher.Publish(t.Context(), book(id))
			}
		}()
		synctest.Wait()
		// The one that waits for a place at the slow one is there already at the others.
		quick.has(t, "the quick one", counted(1, most+2)...)
		pass(time.Hour)
		quick.has(t, "the quick one", counted(most+3, most+100)...)
		slow.has(t, "the slow one", counted(1, most+100)...)
	})
}

// Whoever has called may have hung up right after the work was done. Go takes either of two ways that are open, so once
// says nothing.
func TestDataComeAlsoWhenNobodyWaitsForTheCallAnyMore(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{}
		subscribed(t, program, to, kept.receive)
		gone, leave := context.WithCancel(t.Context())
		leave()
		for _, id := range counted(1, most) {
			publisher.Publish(gone, book(id))
		}
		synctest.Wait()
		kept.has(t, "it", counted(1, most)...)
	})
}

// filled gives a subscriber whose queue is full, until goes is closed.
func filled(
	t *testing.T, program *unisono.Program, publisher unisono.Publisher[back], to *connect.Client, kept *inbox, receive func(context.Context, back) error,
) (goes chan struct{}) {
	t.Helper()
	goes = make(chan struct{})
	kept.does = func(context.Context, string) error { <-goes; return nil }
	subscribed(t, program, to, receive)
	for _, id := range counted(1, most+1) {
		publisher.Publish(t.Context(), book(id))
		// The first one leaves the queue.
		synctest.Wait()
	}
	return goes
}

func TestWhatFindsNoPlaceInTimeIsLostAndTheLogCountsIt(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		full, other := &inbox{}, &inbox{}
		goes := filled(t, program, publisher, to, full, func(ctx context.Context, returned back) error { return full.receive(ctx, returned) })
		subscribed(t, program, to, other.receive)
		for _, one := range []struct {
			id          string
			limit, most time.Duration
		}{
			// That a call was too short says nothing of the subscriber, so the next one waits again.
			{"short", 300 * time.Millisecond, 300 * time.Millisecond},
			{"long", time.Hour, time.Second},
			{"nobody waits any more", time.Hour, 0},
		} {
			ctx, end := context.WithTimeout(t.Context(), one.limit)
			begun := time.Now()
			publisher.Publish(ctx, book(one.id))
			end()
			if took := time.Since(begun); took != one.most {
				t.Errorf("%s: whoever publishes waits for %s", one.id, took)
			}
			pass(10 * time.Second)
			other.has(t, one.id, one.id)
		}
		// It would fill the log: a line comes at once, and the next one a second later, with all until then.
		begun := time.Now()
		for _, id := range counted(1, 97) {
			publisher.Publish(t.Context(), book(id))
		}
		if took := time.Since(begun); took > 0 {
			t.Errorf("whoever publishes waits for %s", took)
		}
		pass(10 * time.Second)
		publisher.Publish(t.Context(), book("one more"))
		var lost []string
		for _, line := range saysOf(t, map[string]string{
			"level": "ERROR", "part": "unisono/subscribe", "msg": "a subscriber has lost data: its queue is full", "data": "library.books.v1.ReturnedBook",
		}) {
			lost = append(lost, line["lost"])
		}
		expect(t, lost, "1", "2", "3", "4", "100", "101")
		close(goes)
		synctest.Wait()
		// It has places again.
		for _, id := range counted(2000, 2000+most) {
			publisher.Publish(t.Context(), book(id))
			synctest.Wait()
		}
		full.has(t, "the full one", append(counted(1, most+1), counted(2000, 2000+most)...)...)
	})
}

// The log hears of what is lost in a while, and a program that stops does not wait for that.
func TestAProgramThatStopsTellsOfAllThatWasLost(t *testing.T) {
	t.Parallel()
	for name, ends := range map[string]func(*testing.T, *unisono.Program){
		"Serve": func(t *testing.T, program *unisono.Program) { answering(t, program)() },
		"Delivered": func(t *testing.T, program *unisono.Program) {
			if err := program.Delivered(t.Context()); err != nil {
				t.Error(err)
			}
		},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				program := library(t)
				publisher, to := published(t, program)
				full := &inbox{}
				goes := filled(t, program, publisher, to, full, func(ctx context.Context, returned back) error { return full.receive(ctx, returned) })
				for range 50 {
					publisher.Publish(t.Context(), book("lost"))
				}
				close(goes)
				ends(t, program)
				var lost []string
				for _, line := range logged.lines(t, map[string]string{"level": "ERROR", "part": "unisono/subscribe", "msg": "a subscriber has lost data: its queue is full"}) {
					if strings.Contains(line["subscriber"], "TestAProgramThatStopsTellsOfAllThatWasLost") {
						lost = append(lost, line["lost"])
					}
				}
				if len(lost) < 2 || lost[len(lost)-1] != "50" {
					t.Errorf("the log says %v", lost)
				}
			})
		})
	}
}

// A subscriber that was stuck is one like all others as soon as it goes on.
func TestWhoeverPublishesWaitsAgainForOneThatHasGoneOn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{does: func(_ context.Context, id string) error {
			switch id {
			case "1":
				time.Sleep(10 * time.Second)
			case "2000":
				time.Sleep(500 * time.Millisecond)
			}
			return nil
		}}
		subscribed(t, program, to, kept.receive)
		for _, all := range [][]string{counted(1, most+1), counted(2000, 2000+most)} {
			for _, id := range all {
				publisher.Publish(t.Context(), book(id))
				synctest.Wait()
			}
			publisher.Publish(t.Context(), book("the last"))
			pass(time.Minute)
		}
		kept.has(t, "it", append(append(counted(1, most+1), counted(2000, 2000+most)...), "the last")...)
	})
}

// publishing publishes in one method, and only reads in the other one.
type publishing struct {
	logic

	returned unisono.Publisher[back]
}

func (p publishing) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	p.returned.Publish(ctx, book(request.GetId()))
	return p.logic.GetBook(ctx, wanted("good"))
}

// One that is stuck for ever is the fault of its author alone: neither the calls that publish nor the others hear of it.
func TestASubscriberThatIsStuckDoesNotStopTheProgram(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithCallsAtOnce(4))
		publisher, to := published(t, program)
		stuck, other := &inbox{}, &inbox{}
		goes := filled(t, program, publisher, to, stuck, stuck.receive)
		subscribed(t, program, to, other.receive)
		routes, err := program.Open(component(t, program, func(server *connect.Server) {
			booksv1.RegisterBooksServiceHandler(server, publishing{returned: publisher})
		}))
		if err != nil {
			t.Fatal(err)
		}
		calls := func(method, input string) {
			begun, answer := time.Now(), httptest.NewRecorder()
			request := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/library.books.v1.BooksService/"+method, strings.NewReader(input))
			request.Header.Set("Content-Type", "application/json")
			routes.ServeHTTP(answer, request)
			if took := time.Since(begun); answer.Code != http.StatusOK || took > 2*time.Second {
				t.Errorf("%s: %d after %s: %s", method, answer.Code, took, answer.Body)
			}
		}
		for _, id := range counted(1, 40) {
			go calls("GetBook", `{"id": "`+id+`"}`)
		}
		// All places are taken by now.
		synctest.Wait()
		go calls("FindBooks", "{}")
		pass(3 * time.Second)
		other.mu.Lock()
		slices.SortFunc(other.got, func(a, b string) int { return cmp.Or(len(a)-len(b), strings.Compare(a, b)) })
		other.mu.Unlock()
		other.has(t, "the other one", counted(1, 40)...)
		close(goes)
		synctest.Wait()
		calls("GetBook", `{"id": "again"}`)
		synctest.Wait()
		stuck.has(t, "the one that was stuck", append(counted(1, most+1), "again")...)
	})
}

// One with a full queue keeps nothing from another one that has a place again.
func TestPlacesOfTwoAreWaitedForSideBySide(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		goes := make(chan struct{})
		stuck := &inbox{does: func(context.Context, string) error { <-goes; return nil }}
		subscribed(t, program, to, stuck.receive)
		var comes time.Time
		other := &inbox{does: func(_ context.Context, id string) error {
			switch id {
			case "1":
				time.Sleep(500 * time.Millisecond)
			case "the last":
				comes = time.Now()
			}
			return nil
		}}
		subscribed(t, program, to, other.receive)
		for _, id := range counted(1, most+1) {
			publisher.Publish(t.Context(), book(id))
			synctest.Wait()
		}
		begun := time.Now()
		publisher.Publish(t.Context(), book("the last"))
		synctest.Wait()
		other.has(t, "the other one", append(counted(1, most+1), "the last")...)
		if took := comes.Sub(begun); took != 500*time.Millisecond {
			t.Errorf("it comes after %s", took)
		}
		close(goes)
	})
}

func TestWhoeverWaitsForAPlaceGetsItInTurn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		full := &inbox{}
		goes := filled(t, program, publisher, to, full, func(ctx context.Context, returned back) error { return full.receive(ctx, returned) })
		for _, id := range counted(most+2, most+20) {
			go publisher.Publish(t.Context(), book(id))
			synctest.Wait()
		}
		// The log does not hear it from each of them.
		if said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe"}); len(said) != 1 {
			t.Errorf("the log says %v", said)
		}
		close(goes)
		synctest.Wait()
		full.has(t, "the full one", counted(1, most+20)...)
	})
}

// Each publishes into the full queue of the other one, and neither looks at what it gets meanwhile.
func TestTwoThatWaitForEachOtherGoOn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		books, to := published(t, program)
		loans, err := program.Publisher[*loansv1.NewLoan]()
		if err != nil {
			t.Fatal(err)
		}
		goes, kept := make(chan struct{}), &inbox{}
		var heard atomic.Int64
		first := true
		kept.does = func(ctx context.Context, id string) error {
			if id == "1" {
				<-goes
				loans.Publish(ctx, &loansv1.NewLoan{})
			}
			return nil
		}
		subscribed(t, program, to, func(ctx context.Context, returned back) error { return kept.receive(ctx, returned) })
		if err := program.Subscribe(to, func(ctx context.Context, _ *loansv1.NewLoan) error {
			heard.Add(1)
			if first {
				first = false
				<-goes
				books.Publish(ctx, book("from the other one"))
			}
			return nil
		}); err != nil {
			t.Fatal(err)
		}
		for _, id := range counted(1, most+1) {
			books.Publish(t.Context(), book(id))
			loans.Publish(t.Context(), &loansv1.NewLoan{})
			synctest.Wait()
		}
		close(goes)
		pass(3 * time.Second)
		kept.mu.Lock()
		defer kept.mu.Unlock()
		if len(kept.got) < most+1 || heard.Load() < most+1 {
			t.Errorf("one got %d, and the other one %d", len(kept.got), heard.Load())
		}
		if lost := saysOf(t, map[string]string{"level": "ERROR", "part": "unisono/subscribe", "lost": "1"}); len(lost) == 0 {
			t.Error("the log does not say what was lost")
		}
	})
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
		publisher, to := published(t, program)
		bad, good := &inbox{does: stumbles}, &inbox{}
		subscribed(t, program, to, func(ctx context.Context, returned back) error { return bad.receive(ctx, returned) })
		subscribed(t, program, to, good.receive)
		all := []string{"first", "error", "second", "code", "panic", "last"}
		for _, id := range all {
			publisher.Publish(t.Context(), book(id))
		}
		// Nothing is tried again.
		pass(time.Hour)
		bad.has(t, "the bad one", all...)
		good.has(t, "the good one", all...)
		said := saysOf(t, map[string]string{"level": "ERROR", "part": "unisono/subscribe", "data": "library.books.v1.ReturnedBook"})
		if len(said) != 3 || said[0]["types"] != "*errors.errorString" || said[1]["code"] != "unavailable" || said[2]["code"] != "internal" {
			t.Errorf("the log says %v", said)
		}
		if broke := logged.lines(t, map[string]string{"part": "unisono/panic", "data": "library.books.v1.ReturnedBook"}); len(broke) == 0 ||
			!strings.Contains(broke[0]["place"], "subscribe_test.go:") {
			t.Errorf("the log says of the panic %v", broke)
		}
		var codes []string
		for _, line := range saysOf(t, map[string]string{"level": "INFO", "part": "unisono/log", "msg": "received", "data": "library.books.v1.ReturnedBook"}) {
			codes = append(codes, line["code"])
			if len(line["trace"]) != 32 {
				t.Errorf("there is no number in %v", line)
			}
		}
		expect(t, codes, "ok", "unknown", "ok", "unavailable", "internal", "ok")
	})
}

// A test ends its goroutine when it fails. What waits behind it still comes.
func TestASubscriberThatEndsItsGoroutineEndsNothingElse(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{does: func(_ context.Context, id string) error {
			if id == "1" {
				runtime.Goexit()
			}
			return nil
		}}
		subscribed(t, program, to, kept.receive)
		for _, id := range counted(1, 3) {
			publisher.Publish(t.Context(), book(id))
		}
		synctest.Wait()
		kept.has(t, "it", counted(1, 3)...)
		if err := program.Delivered(t.Context()); err != nil {
			t.Error(err)
		}
	})
}

type readerKey struct{}

// Who has called stays with the call, and so does its end. Only its place in the chain of calls goes along.
func TestASubscriberWorksInNobodysName(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeForACall(30*time.Second, 40*time.Second))
		publisher, to := published(t, program)
		come := make(chan context.Context, 1)
		subscribed(t, program, to, func(ctx context.Context, _ back) error {
			come <- ctx
			time.Sleep(time.Second)
			return ctx.Err()
		})
		header := connect.Header{}
		header.Set("Traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")
		trace, _ := unisono.ReadTrace(&header)
		ctx, leave := context.WithTimeout(unisono.WithTrace(context.WithValue(t.Context(), readerKey{}, "ben"), trace), time.Millisecond)
		publisher.Publish(ctx, book("one"))
		leave()
		synctest.Wait()
		if len(come) == 0 {
			t.Fatal("nothing came")
		}
		inside := <-come
		if inside.Value(readerKey{}) != nil {
			t.Error("it knows who has called")
		}
		if its, _ := unisono.TraceOf(inside); its != trace {
			t.Errorf("its place is %v", its)
		}
		if until, _ := inside.Deadline(); time.Until(until) != 40*time.Second {
			t.Errorf("it has time for %s", time.Until(until))
		}
		pass(500 * time.Millisecond)
		if inside.Err() != nil {
			t.Error("it ends with the call")
		}
		pass(time.Second)
	})
}

func TestTheLogSaysThatTheWorkOfASubscriberGoesOnAfterItsTime(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeForACall(time.Second, 2*time.Second))
		publisher, to := published(t, program)
		subscribed(t, program, to, func(context.Context, back) error { time.Sleep(time.Minute); return nil })
		publisher.Publish(t.Context(), book("one"))
		pass(10 * time.Second)
		if said := saysOf(t, map[string]string{"level": "WARN", "part": "unisono/subscribe"}); len(said) != 1 || said[0]["msg"] != "the work of a subscriber goes on after its time" {
			t.Errorf("the log says %v", said)
		}
		pass(time.Minute)
	})
}

func TestAnEmptyPublisherReachesNobody(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		unisono.Publisher[back]{}.Publish(t.Context(), book("one"))
		program := library(t)
		publisher, _ := published(t, program)
		publisher.Publish(t.Context(), book("two"))
		if err := program.Delivered(t.Context()); err != nil {
			t.Error(err)
		}
	})
}

func TestDeliveredWaitsForAllThatWasPublished(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{}
		kept.does = func(ctx context.Context, id string) error {
			time.Sleep(time.Second)
			if id == "1" {
				publisher.Publish(ctx, book("one more"))
			}
			return nil
		}
		subscribed(t, program, to, kept.receive)
		publisher.Publish(t.Context(), book("1"))
		publisher.Publish(t.Context(), book("2"))
		short, end := context.WithTimeout(t.Context(), 1500*time.Millisecond)
		defer end()
		err := program.Delivered(short)
		refused(t, err, "subscribers have not done everything that was published: 2 messages are left: context deadline exceeded")
		if !errors.Is(err, context.DeadlineExceeded) {
			t.Error("it is not the error of the context")
		}
		if err := program.Delivered(t.Context()); err != nil {
			t.Error(err)
		}
		kept.has(t, "it", "1", "2", "one more")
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

// pass lets so much time go by, and all do what they have to do by then.
func pass(most time.Duration) {
	time.Sleep(most)
	synctest.Wait()
}

// returning publishes only when its work is done, a while after the program was told to stop.
type returning struct {
	booksv1.UnimplementedBooksServiceHandler

	returned unisono.Publisher[back]
}

func (r returning) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	time.Sleep(time.Second)
	for range 5 {
		r.returned.Publish(ctx, book(request.GetId()))
	}
	return logic{}.GetBook(ctx, wanted("a-book"))
}

// First the calls end, and then the subscribers do what was published, also by one of them.
func TestAProgramThatStopsDoesWhatWasPublished(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, err := program.Publisher[back]()
		if err != nil {
			t.Fatal(err)
		}
		loans, err := program.Publisher[*loansv1.NewLoan]()
		if err != nil {
			t.Fatal(err)
		}
		shelf := component(t, program, func(server *connect.Server) {
			booksv1.RegisterBooksServiceHandler(server, returning{returned: publisher})
		})
		to := program.Nearby(shelf)
		kept := &inbox{does: func(ctx context.Context, _ string) error {
			time.Sleep(time.Second)
			loans.Publish(ctx, &loansv1.NewLoan{})
			return ctx.Err()
		}}
		subscribed(t, program, to, kept.receive)
		var lent atomic.Int64
		if err := program.Subscribe(to, func(ctx context.Context, _ *loansv1.NewLoan) error {
			time.Sleep(2 * time.Second)
			// It may call a neighbour meanwhile.
			_, err := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, newSlow().component))).GetBook(ctx, wanted("a-book"))
			lent.Add(1)
			return err
		}); err != nil {
			t.Fatal(err)
		}
		end := answering(t, program)
		go func() { _, _ = booksv1.NewBooksServiceClient(to).GetBook(t.Context(), wanted("one")) }()
		synctest.Wait()
		begun := time.Now()
		end()
		if took := time.Since(begun); took < 12*time.Second || took > 13*time.Second {
			t.Errorf("it ends after %s", took)
		}
		kept.has(t, "the first", "one", "one", "one", "one", "one")
		if many := lent.Load(); many != 5 {
			t.Errorf("the second got %d", many)
		}
	})
}

func TestAProgramThatStopsWaitsForSubscribersNoLongerThanItsTime(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t, unisono.WithTimeToFinish(5*time.Second))
		publisher, to := published(t, program)
		subscribed(t, program, to, func(context.Context, back) error { time.Sleep(2 * time.Second); return nil })
		end := answering(t, program)
		for _, id := range counted(1, 77) {
			publisher.Publish(t.Context(), book(id))
		}
		begun := time.Now()
		end()
		if took := time.Since(begun); took != 5*time.Second {
			t.Errorf("it ends after %s", took)
		}
		if said := logged.lines(t, map[string]string{
			"level": "WARN", "part": "unisono/serve", "msg": "subscribers did not finish in time", "left": "75",
		}); len(said) != 1 {
			t.Errorf("the log says %v", said)
		}
		pass(time.Hour)
	})
}

// As long as the program answers at another address, its subscribers go on, and nobody waits for them.
func TestOnlyTheLastAddressWaitsForTheSubscribers(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program := library(t)
		publisher, to := published(t, program)
		kept := &inbox{does: func(context.Context, string) error { time.Sleep(10 * time.Second); return nil }}
		subscribed(t, program, to, kept.receive)
		first, last := answering(t, program), answering(t, program)
		synctest.Wait()
		publisher.Publish(t.Context(), book("one"))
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
				publisher, to := published(t, program)
				done := &inbox{}
				subscribed(t, program, to, func(ctx context.Context, returned back) error {
					time.Sleep(time.Second)
					return done.receive(ctx, returned)
				})
				ctx, stop := context.WithCancel(t.Context())
				near, far := net.Pipe()
				listener := inMemory{quiet{make(chan struct{})}, make(chan net.Conn, 1)}
				listener.comes <- far
				served := make(chan error)
				go func() {
					served <- program.Serve(ctx, listener, http.HandlerFunc(func(_ http.ResponseWriter, request *http.Request) {
						time.Sleep(time.Second)
						publisher.Publish(context.WithoutCancel(request.Context()), book("one"))
					}))
				}()
				end := answering(t, program)
				protocols := &http.Protocols{}
				protocols.SetUnencryptedHTTP2(true)
				caller := &http.Transport{Protocols: protocols, DialContext: func(context.Context, string, string) (net.Conn, error) { return near, nil }}
				go func() {
					request, _ := http.NewRequestWithContext(t.Context(), http.MethodGet, "http://library/", http.NoBody)
					if answer, err := caller.RoundTrip(request); err == nil {
						_ = answer.Body.Close()
					}
				}()
				synctest.Wait()
				if goes {
					_ = near.Close()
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

// A test makes many programs, and a subscriber often has the way to the neighbour that publishes.
func TestAProgramWithASubscriptionGoesWhenNobodyHasIt(t *testing.T) {
	t.Parallel()
	program := func() weak.Pointer[unisono.Program] {
		program := library(t)
		_, to := published(t, program)
		subscribed(t, program, to, func(context.Context, back) error { runtime.KeepAlive(to); return nil })
		return weak.Make(program)
	}()
	for range 200 {
		runtime.GC()
		if program.Value() == nil {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Error("it stays in the memory")
}

func TestASubscriptionThatCannotBeIsRefused(t *testing.T) {
	t.Parallel()
	program, other := library(t), library(t)
	receive := (&inbox{}).receive
	to := program.Nearby(component(t, program, newSlow().component))
	refused(t, program.Subscribe(to, receive),
		"nobody in this program publishes library.books.v1.ReturnedBook: ask for its Publisher before you subscribe")
	_, _ = published(t, program)
	_, err := program.Publisher[back]()
	refused(t, err, "library.books.v1.ReturnedBook has a publisher already: who subscribes names one neighbour, and would get what another one publishes")
	far, err := program.At("http://127.0.0.1:9001")
	if err != nil {
		t.Fatal(err)
	}
	_, beside := published(t, other)
	for what, client := range map[string]*connect.Client{
		"over the network": far, "in another program": beside, "a component of another program": program.Nearby(component(t, other, newSlow().component)), "none": nil,
	} {
		if err := program.Subscribe(client, receive); err == nil ||
			err.Error() != "nobody can subscribe to library.books.v1.ReturnedBook of a neighbour in another program yet: only to that of one in this program, to which Nearby gives the way" {
			t.Errorf("%s: %v", what, err)
		}
	}
	refused(t, program.Subscribe[back](to, nil), "no function is given that gets library.books.v1.ReturnedBook")
	_, err = program.Publisher[proto.Message]()
	refused(t, err, "a publisher is one of a message, such as *booksv1.ReturnedBook, and protoreflect.ProtoMessage is none")
	// Neither of them has left anything behind.
	if err := program.Subscribe(to, receive); err != nil {
		t.Error(err)
	}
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
		publisher, to := published(t, program)
		kept := &inbox{does: func(ctx context.Context, id string) error {
			noted.note(fmt.Sprint("the work in ", ctx.Value(noteKey{})))
			return stumbles(ctx, id)
		}}
		subscribed(t, program, to, kept.receive)
		for id, code := range map[string]string{"one": "ok", "error": "unknown", "code": "unavailable", "panic": "internal"} {
			publisher.Publish(t.Context(), book(id))
			synctest.Wait()
			expect(t, noted.all(t, 1), "a begins library.books.v1.ReturnedBook for true", "ab begins library.books.v1.ReturnedBook for true",
				"ac begins library.books.v1.ReturnedBook for true", "the work in ac", "c ends "+code, "a ends "+code)
		}
	})
}

func expect(t *testing.T, seen []string, expected ...string) {
	t.Helper()
	if !slices.Equal(seen, expected) {
		t.Errorf("expected: %q\nseen:     %q", expected, seen)
	}
}
