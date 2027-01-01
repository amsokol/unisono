package unisono

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"reflect"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"weak"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

const (
	// toDo is how many messages a subscriber may have before it, beside the one that it is at.
	toDo = 1000
	// forAPlace is how long whoever publishes waits for a place among them. Who publishes may have a place of the program
	// meanwhile, and somebody who waits for the answer.
	forAPlace = time.Second
	// aLine is how long the log hears no more of the same of one subscriber.
	aLine = time.Second
)

// A Publisher gives data to whoever has subscribed to them in the same program. The program makes it with
// [Program.Publisher], and the component gets it when it is made. The zero Publisher reaches nobody: take it for a test
// of the component alone.
type Publisher[Data proto.Message] struct{ to *publication[Data] }

// Publish gives each subscriber a copy of data, and does not wait until any of them has done anything with it:
//
//	if err := tx.Commit(ctx); err != nil {
//		return nil, err
//	}
//	s.returned.Publish(ctx, returned)
//
// What one goroutine publishes comes in its order. A subscriber may have 1000 messages before it. When one has as many,
// Publish waits for a place, for a second at most and no longer than ctx lasts. All the others have the data before that.
// Without a place they are lost for that one, and the log says so. When the second has brought none, nobody waits for that
// subscriber again until it has a place. An end of ctx alone loses nothing.
//
// Nothing is kept: a program that is killed loses what was not done yet. What must not be lost belongs into a database of
// the application.
func (p Publisher[Data]) Publish(ctx context.Context, data Data) {
	if p.to == nil {
		return
	}
	trace, _ := TraceOf(ctx)
	var full []func()
	for _, one := range p.to.subscribers() {
		its := proto.CloneOf(data)
		waiting := published{trace, func(ctx context.Context) error { return one.receive(ctx, its) }}
		if !one.begins(waiting) {
			full = append(full, func() { one.waits(ctx, waiting) })
		}
	}
	var all sync.WaitGroup
	for _, waits := range full {
		all.Go(waits)
	}
	all.Wait()
}

// Publisher gives what a component of this program publishes these messages with. It is given before anybody can
// subscribe to them:
//
//	returned, err := program.Publisher[*booksv1.ReturnedBook]()
//	shelf := books.NewShelf(returned)
//
// It gives an error when it was given already: a message has one publisher in a program.
func (p *Program) Publisher[Data proto.Message]() (Publisher[Data], error) {
	kind, name := reflect.TypeFor[Data](), ""
	if kind.Kind() != reflect.Pointer {
		return Publisher[Data]{}, fmt.Errorf("a publisher is one of a message, such as *booksv1.ReturnedBook, and %s is none", kind)
	}
	name = nameOfData[Data]()
	publication := &publication[Data]{}
	if !p.subscriptions.add(kind, publication) {
		return Publisher[Data]{}, fmt.Errorf("%s has a publisher already: who subscribes names one neighbour, and would get what another one publishes", name)
	}
	return Publisher[Data]{publication}, nil
}

// Subscribe lets receive get what a neighbour in this program publishes from now on. The neighbour is named by the way to
// it, which [Program.Nearby] gives:
//
//	err = program.Subscribe(toBooks, letters.Returned)
//
// It gets one message after the other, each once, and beside all calls: in nobody's name, and for as long as a call may
// take. An error or a panic is a line in the log, and then the next one comes. [Program.Serve] ends when it has done all
// that was published.
//
// Whether that neighbour is the one that publishes them nobody checks: name the right one, for it will matter when the
// two live in two programs.
//
// It gives an error when the neighbour is not in this program, which is not built yet, or when nobody publishes this
// message.
func (p *Program) Subscribe[Data proto.Message](publishes *connect.Client, receive func(context.Context, Data) error) error {
	kind := reflect.TypeFor[Data]()
	if kind.Kind() != reflect.Pointer {
		return fmt.Errorf("one subscribes to a message, such as *booksv1.ReturnedBook, and %s is none", kind)
	}
	name := nameOfData[Data]()
	if receive == nil {
		return fmt.Errorf("no function is given that gets %s", name)
	}
	if !p.subscriptions.nearby.has(publishes) {
		return fmt.Errorf("nobody can subscribe to %s of a neighbour in another program yet: only to that of one in this program, to which Nearby gives the way", name)
	}
	to, is := p.subscriptions.of(kind).(*publication[Data])
	if !is {
		return fmt.Errorf("nobody in this program publishes %s: ask for its Publisher before you subscribe", name)
	}
	its := &queue{program: p, delivery: Delivery{Data: name, Subscriber: nameOf(receive)}, waiting: make(chan published, toDo)}
	p.subscriptions.hasQueue(its)
	to.add(subscriber[Data]{its, receive})
	return nil
}

// Delivered waits until the subscribers of this program have done all that was published, also by one of them meanwhile,
// or until ctx ends, and then the error says how much is left. [Program.Serve] does it by itself. It is for a test, and for
// a server of the application's own, when its calls have ended.
func (p *Program) Delivered(ctx context.Context) error {
	defer p.subscriptions.tellsTheRest()
	if noneLeft(ctx, &p.subscriptions.undone) {
		return nil
	}
	return fmt.Errorf("subscribers have not done everything that was published: %d messages are left: %w", p.subscriptions.undone.Load(), ctx.Err())
}

func nameOfData[Data proto.Message]() string {
	var none Data
	return string(none.ProtoReflect().Descriptor().FullName())
}

// nameOf gives the function its name in the code, so that the log can say who has subscribed.
func nameOf(function any) string {
	return strings.TrimSuffix(runtime.FuncForPC(reflect.ValueOf(function).Pointer()).Name(), "-fm")
}

// subscriptions are all those of a program.
type subscriptions struct {
	mu sync.Mutex
	// published has a publication for each message that somebody publishes, by the type of the message.
	published map[reflect.Type]any
	queues    []*queue
	nearby    *ways
	// undone counts what was published and is not done yet, for each subscriber.
	undone atomic.Int64
}

func newSubscriptions() *subscriptions {
	return &subscriptions{published: map[reflect.Type]any{}, nearby: &ways{all: map[weak.Pointer[connect.Client]]struct{}{}}}
}

func (s *subscriptions) add(kind reflect.Type, publication any) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, has := s.published[kind]; has {
		return false
	}
	s.published[kind] = publication
	return true
}

func (s *subscriptions) of(kind reflect.Type) any {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.published[kind]
}

func (s *subscriptions) hasQueue(one *queue) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.queues = append(s.queues, one)
}

// tellsTheRest lets the log hear now of what it would hear in a while: the program ends, or somebody looks.
func (s *subscriptions) tellsTheRest() {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, one := range s.queues {
		one.mu.Lock()
		lost, isMore := one.rest()
		one.mu.Unlock()
		if isMore {
			one.hasLost(context.Background(), lost)
		}
	}
}

// ways are those to the components of a program, for as long as somebody has them.
type ways struct {
	mu  sync.Mutex
	all map[weak.Pointer[connect.Client]]struct{}
}

// add keeps neither the way nor the program in the memory: a subscriber may have the way, and the program the subscriber.
func (w *ways) add(client *connect.Client) {
	w.mu.Lock()
	defer w.mu.Unlock()
	way := weak.Make(client)
	w.all[way] = struct{}{}
	runtime.AddCleanup(client, w.goes, way)
}

func (w *ways) goes(way weak.Pointer[connect.Client]) {
	w.mu.Lock()
	defer w.mu.Unlock()
	delete(w.all, way)
}

func (w *ways) has(client *connect.Client) bool {
	w.mu.Lock()
	defer w.mu.Unlock()
	_, is := w.all[weak.Make(client)]
	return is && client != nil
}

// A publication is one message of a program, and who has subscribed to it.
type publication[Data proto.Message] struct {
	mu sync.Mutex
	to []subscriber[Data]
}

func (p *publication[Data]) add(one subscriber[Data]) {
	p.mu.Lock()
	defer p.mu.Unlock()
	// Somebody may go through those that there are.
	p.to = append(slices.Clip(p.to), one)
}

func (p *publication[Data]) subscribers() []subscriber[Data] {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.to
}

type subscriber[Data proto.Message] struct {
	*queue

	receive func(context.Context, Data) error
}

// published is one message for one subscriber: the place of whoever has published it in the chain of calls, and what is to
// be done with it.
type published struct {
	trace Trace
	work  func(context.Context) error
}

// A queue is what one subscriber has before it. It has a goroutine only while there is something.
type queue struct {
	program  *Program
	delivery Delivery
	waiting  chan published
	// left counts what is in the queue, with the one that is at work.
	left atomic.Int64
	// isStuck is so from when somebody has waited for a place in vain until there is one again.
	isStuck atomic.Bool

	mu sync.Mutex
	// warned is when the log heard last that somebody waits for a place.
	warned time.Time
	// lost counts the messages that had no place, and told those of which the log has heard. While isTelling is so, it
	// hears of the next ones in a while.
	lost, told int64
	isTelling  bool
}

// begins puts this into the queue when there is a place, and asks nothing else: whoever has published may have gone.
func (q *queue) begins(one published) bool {
	// Somebody who waits for all to be done sees at no moment that nothing is left.
	q.program.places.atWork.Add(1)
	q.program.subscriptions.undone.Add(1)
	return q.takes(one)
}

func (q *queue) takes(one published) bool {
	select {
	case q.waiting <- one:
		q.has()
		return true
	default:
		return false
	}
}

// has lets a goroutine begin when none is at work.
func (q *queue) has() {
	q.isStuck.Store(false)
	if q.left.Add(1) == 1 {
		go q.next()
	}
}

// waits for a place, in turn with all others who do. Without one this is lost for the one subscriber.
func (q *queue) waits(ctx context.Context, one published) {
	if !q.isStuck.Load() {
		q.warns(ctx)
		enough := time.NewTimer(forAPlace)
		defer enough.Stop()
		select {
		case q.waiting <- one:
			q.has()
			return
		case <-enough.C:
			q.isStuck.Store(true)
		case <-ctx.Done():
		}
		// The place may have come at the same moment.
		if q.takes(one) {
			return
		}
	}
	q.loses(ctx)
	q.isDone()
}

// warns says, and not more often than the log wants to hear it, that somebody waits.
func (q *queue) warns(ctx context.Context) {
	q.mu.Lock()
	isNews := time.Since(q.warned) >= aLine
	if isNews {
		q.warned = time.Now()
	}
	q.mu.Unlock()
	if isNews {
		q.line(ctx, slog.LevelWarn, "the queue of a subscriber is full, and whoever publishes waits")
	}
}

// loses counts one more. The log hears of the first at once, and then of all together that come within a while.
func (q *queue) loses(ctx context.Context) {
	q.mu.Lock()
	q.lost++
	isFirst := !q.isTelling
	q.isTelling = true
	q.mu.Unlock()
	if isFirst {
		q.tells(ctx)
	}
}

// tells lets the log hear of those that it does not know yet, and looks again in a while, until there are none.
func (q *queue) tells(ctx context.Context) {
	q.mu.Lock()
	lost, isMore := q.rest()
	q.isTelling = isMore
	q.mu.Unlock()
	if !isMore {
		return
	}
	q.hasLost(ctx, lost)
	time.AfterFunc(aLine, func() { q.tells(context.Background()) })
}

// rest gives how many were lost, and whether the log does not know it yet. Whoever asks holds mu.
func (q *queue) rest() (lost int64, isMore bool) {
	isMore = q.lost > q.told
	q.told = q.lost
	return q.lost, isMore
}

func (q *queue) hasLost(ctx context.Context, all int64) {
	q.line(ctx, slog.LevelError, "a subscriber has lost data: its queue is full", "lost", all)
}

func (q *queue) isDone() {
	q.program.subscriptions.undone.Add(-1)
	q.program.places.atWork.Add(-1)
}

// next lets the subscriber do one, and another goroutine the one behind it: the subscriber may end this one, as a test does
// that fails there.
func (q *queue) next() {
	defer func() {
		q.isDone()
		if q.left.Add(-1) > 0 {
			go q.next()
		}
	}()
	q.does(<-q.waiting)
}

// does one, in nobody's name. Only the place in the chain of calls is that of whoever has published it.
func (q *queue) does(one published) {
	ctx := context.Background()
	if one.trace != (Trace{}) {
		ctx = WithTrace(ctx, one.trace)
	}
	ctx, end := context.WithTimeout(ctx, q.program.bounds.atMost)
	defer end()
	var followers []func(End)
	for _, extension := range q.program.extensions {
		// Nobody tries it again, so one that breaks keeps nothing from the subscriber.
		_ = q.orBroke(ctx, func() error {
			its := q.delivery
			followed, ended := extension.FollowDelivery(ctx, &its)
			if ended != nil {
				followers = append(followers, ended)
			}
			ctx = followed
			return nil
		})
	}
	said := q.orBroke(ctx, func() error { return q.inTime(ctx, one.work) })
	if said != nil {
		q.line(ctx, slog.LevelError, "a subscriber did not do its work", saidOf(said)...)
	}
	for _, ended := range slices.Backward(followers) {
		_ = q.orBroke(ctx, func() error { ended(End{Err: named(said)}); return nil })
	}
}

// inTime says in the log when the work takes too long: Go stops none.
func (q *queue) inTime(ctx context.Context, work func(context.Context) error) error {
	done := make(chan struct{})
	defer close(done)
	defer context.AfterFunc(ctx, func() {
		if !errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return
		}
		select {
		case <-done:
		case <-time.After(aWhile):
			q.line(ctx, slog.LevelWarn, "the work of a subscriber goes on after its time")
		}
	})()
	return work(ctx)
}

func (q *queue) orBroke(ctx context.Context, do func() error) (err error) {
	defer func() {
		if recover() != nil {
			logPanic(ctx, "data", q.delivery.Data)
			err = connect.NewError(connect.CodeInternal, "The subscriber broke.")
		}
	}()
	return do()
}

func (q *queue) line(ctx context.Context, level slog.Level, says string, more ...any) {
	slog.Log(ctx, level, says, append([]any{"part", "unisono/subscribe", "data", q.delivery.Data, "subscriber", q.delivery.Subscriber}, more...)...)
}

// saidOf is what the log may say of an error: of one of Connect its code and its name, of another one the types, and never
// its words, which may quote the data.
func saidOf(why error) []any {
	said := problem.Find(why)
	if said == nil {
		return []any{"types", typesOf(why)}
	}
	return append([]any{"code", said.Code().String(), "name", ProblemName(why)}, unreached(why)...)
}
