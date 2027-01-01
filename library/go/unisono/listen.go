package unisono

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"reflect"
	"runtime"
	"sync"
	"sync/atomic"
	"time"

	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	eventv1 "github.com/amsokol/unisono/library/go/generated/unisono/event/v1"
)

// A Question asks a method that tells an event what is new. The contract gives each such method one.
type Question interface {
	proto.Message
	GetAfter() string
	GetLimit() int32
}

// News are the answer: `events`, the oldest first, and the mark behind them.
type News interface {
	proto.Message
	GetMark() string
}

// A Listener hears the events of a neighbour. The program asks what is new since its mark, and the three functions
// keep that mark and do the work. Each listener has a mark of its own: two that share one lose events, because one moves
// it past what the other has not heard. Whoever wants other events with Only begins with another mark.
//
//	return unisono.Listener[*booksv1.ListReturnedBooksRequest, *booksv1.ListReturnedBooksResponse]{
//		Mark: n.mark, Heard: n.returned, Begin: n.begins,
//	}
//
// Several copies of a program may run with the same mark. All of them get the same events, and the one that moves the
// mark first has done the work.
//
// The context of each function has what stood around the listener, and goes out to neighbours in the name that the
// listener was given. It ends when the longest time for a call is over, see [WithTimeForACall]. That of Heard and Begin
// does not end when the listener is told to stop: the work is carried to its end, and [HungUp] tells of it. An error, and a
// panic, is written into the log, of an error its types and not its words. Then the program tries again, after a second and
// then after longer pauses, up to a minute, for as long as it takes. So it does not go past an event that fails: only Heard
// can say that one is to be left out, and move the mark.
type Listener[Q Question, A News] struct {
	// Only says which events it wants, by the fields of the question, and nil means all. `after` and `limit` are not its
	// to say.
	Only Q
	// Limit is how many events come at once at most. By itself it is as many as the contract allows. After an error it
	// is one, and then more again.
	Limit int32
	// Every is how long the program waits after an answer that was not full before it asks again. By itself it is a
	// second. After a full one it asks at once.
	Every time.Duration

	// Mark gives the mark that is kept, and "" when there is none yet.
	Mark func(ctx context.Context) (string, error)
	// Heard does the work for these events, and moves the mark from after to that of the news, both in one transaction. It
	// moves it only from there, and says whether it has: when another copy of the program was faster, the mark stands
	// elsewhere, the work is undone and it has not. The program then reads the mark and asks again. A database may send the
	// transaction away because of another one, `40001` and `40P01` of SQL. That is no failure and no answer yet: Heard does it
	// once more, for as long as ctx lasts. There may be no events: then only the mark goes on.
	Heard func(ctx context.Context, after string, news A) (moved bool, err error)
	// Begin keeps the first mark, and looks how things stand now: what was before it nobody will tell. The mark was taken
	// before that, so nothing is missed in between, and what comes may be known already. It is asked too when the
	// neighbour no longer knows the mark after, which is "" the first time. It says whether it has moved the mark, as Heard
	// does.
	Begin func(ctx context.Context, after, mark string) (moved bool, err error)
}

// An Identity is in whose name a program calls its neighbours when nobody has called it. That of a program that signs in
// is its `auth.OwnToken`.
type Identity interface {
	// During gives a context in which it calls so.
	During(ctx context.Context) context.Context
}

// Nobody is an [Identity] for a neighbour that answers strangers too. One that does not says so, and then nothing is
// heard. It takes nobody out of a context: a listener that is begun with that of a call asks in the name of whoever has
// called.
var Nobody Identity = nobody{}

type nobody struct{}

func (nobody) During(ctx context.Context) context.Context { return ctx }

// Listen lets the program hear an event of a neighbour for as long as [Program.Serve] answers, in this name. An application
// with a server of its own, which does not call Serve, hears by [Program.ListenUntil]. What it asks is the method of the
// neighbour's client that tells the event:
//
//	err := program.Listen(own, books.ListReturnedBooks, notices.Returned())
//
// It gives an error when the listener is not whole, when the method tells no event, or when the program was not given its
// contract. When the neighbour refuses the question itself, such as for a book that it does not have, the log says so, and
// the program asks again after a minute: [Program.ListenUntil] gives that error to whoever has begun it.
func (p *Program) Listen[Q Question, A News](
	own Identity, ask func(context.Context, Q) (A, error), listener Listener[Q, A],
) error {
	one, err := newHearing(p, own, ask, listener)
	if err != nil {
		return err
	}
	p.listeners.add(func(ctx context.Context) {
		for {
			refused := one.until(ctx)
			if refused == nil {
				return
			}
			one.line(ctx, slog.LevelError, "the neighbour refuses what the listener asks", append(saidOf(refused), "again_in", longestPause)...)
			one.rests(ctx, longestPause)
		}
	})
	return nil
}

// ListenUntil hears an event of a neighbour until ctx ends, or the program stops, and gives nil then. So an application
// for many organisations has one listener for each, and begins and ends them while it runs. What stands in ctx is there for
// the question and for all three functions. One that ends or fails touches no other.
//
//	err := program.ListenUntil(ctx, own, books.ListReturnedBooks, notices.For(organisation).Returned())
//
// It gives an error at once for what [Program.Listen] refuses, and later when the neighbour refuses the question itself,
// `not_found` or `invalid_argument`: to ask again would change nothing. When the neighbour is away, does not let the
// program in or has not got the method, it goes on trying, because that may be over soon, as when programs are replaced.
//
// It comes back when the work that has begun is done. [Program.Serve] waits for it.
func (p *Program) ListenUntil[Q Question, A News](
	ctx context.Context, own Identity, ask func(context.Context, Q) (A, error), listener Listener[Q, A],
) error {
	one, err := newHearing(p, own, ask, listener)
	if err != nil {
		return err
	}
	until, end := p.listeners.enter(ctx)
	defer end()
	return one.until(until)
}

// newHearing refuses a listener that could hear nothing.
func newHearing[Q Question, A News](
	program *Program, own Identity, ask func(context.Context, Q) (A, error), listener Listener[Q, A],
) (*hearing[Q, A], error) {
	var question Q
	var news A
	if any(question) == nil || any(news) == nil {
		return nil, errors.New("a listener names the types of a question and of its answer, as the code of the contract has them")
	}
	asks, tells := question.ProtoReflect().Descriptor(), news.ProtoReflect().Descriptor()
	method, event, err := program.tells(asks.FullName(), tells.FullName())
	if err != nil {
		return nil, err
	}
	refuse := func(why string, about ...any) (*hearing[Q, A], error) {
		return nil, fmt.Errorf("the listener to %s: %s", method.Path, fmt.Sprintf(why, about...))
	}
	after, limit, events := asks.Fields().ByJSONName("after"), asks.Fields().ByJSONName("limit"), tells.Fields().ByJSONName("events")
	rules, err := protovalidate.ResolveFieldRules(limit)
	if err != nil {
		return refuse("%s", err)
	}
	most := rules.GetInt32().GetLte()
	switch {
	case own == nil:
		return refuse("it does not say in whose name it listens. When its neighbour answers strangers, that is unisono.Nobody")
	case ask == nil:
		return refuse("it has no method to ask")
	case listener.Mark == nil || listener.Heard == nil || listener.Begin == nil:
		return refuse("it needs all three, Mark, Heard and Begin")
	case listener.Limit < 0 || listener.Limit > most:
		return refuse("it takes %d events at once, and the contract allows from 1 to %d", listener.Limit, most)
	case listener.Every < 0:
		return refuse("it cannot wait for %s", listener.Every)
	}
	if only := listener.Only.ProtoReflect(); only.IsValid() && (only.Has(after) || only.Has(limit)) {
		return refuse("Only says which events it wants, and not after or limit: those the program says itself")
	}
	if listener.Limit > 0 {
		most = listener.Limit
	}
	every := listener.Every
	if every == 0 {
		every = time.Second
	}
	return &hearing[Q, A]{
		program: program, own: own, ask: ask, listener: listener, method: method, event: event,
		after: after, limit: limit, events: events, most: most, every: every, by: nameOf(listener.Heard),
	}, nil
}

// tells gives the method that takes this question and gives this answer, and the event that it tells.
func (p *Program) tells(question, news protoreflect.FullName) (*Method, string, error) {
	var found *Method
	for _, method := range p.methods {
		if method.input.Descriptor().FullName() != question || method.output != news {
			continue
		}
		if found != nil {
			return nil, "", fmt.Errorf("both %s and %s take %s and give %s, so nobody can tell which of them is asked",
				min(found.Path, method.Path), max(found.Path, method.Path), question, news)
		}
		found = method
	}
	if found == nil {
		return nil, "", fmt.Errorf("the program was given no contract with a method that takes %s and gives %s", question, news)
	}
	event, _ := proto.GetExtension(found.options, eventv1.E_Tells).(*eventv1.Event)
	if event == nil {
		return nil, "", fmt.Errorf("%s tells no event, so there is nothing to listen to", found.Path)
	}
	return found, event.GetName(), nil
}

// nameOf gives the function its name in the code, so that the log can say who listens.
func nameOf(function any) string {
	return runtime.FuncForPC(reflect.ValueOf(function).Pointer()).Name()
}

// listeners are those of a program.
type listeners struct {
	// atWork counts those that have not ended.
	atWork atomic.Int64

	mu sync.Mutex
	// those are the ones that hear for as long as the program answers.
	those []func(context.Context)
	// serves counts at how many addresses it does.
	serves int
	// running ends when the program stops. It is made anew when it answers again.
	running context.Context //nolint:containedctx // It is the time of the program, and no call has it.
	stop    context.CancelFunc
}

func newListeners() *listeners {
	l := &listeners{}
	l.running, l.stop = context.WithCancel(context.Background())
	return l
}

// add lets one more hear, at once when the program answers already.
func (l *listeners) add(one func(context.Context)) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.those = append(l.those, one)
	if l.serves > 0 {
		l.start(one)
	}
}

func (l *listeners) start(one func(context.Context)) {
	l.atWork.Add(1)
	go func(ctx context.Context) {
		defer l.atWork.Add(-1)
		one(ctx)
	}(l.running)
}

// begin lets all of them hear, and gives what stops them again.
func (l *listeners) begin() (end func()) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.serves++; l.serves == 1 {
		if l.running.Err() != nil {
			l.running, l.stop = context.WithCancel(context.Background())
		}
		for _, one := range l.those {
			l.start(one)
		}
	}
	return sync.OnceFunc(func() {
		l.mu.Lock()
		defer l.mu.Unlock()
		if l.serves--; l.serves == 0 {
			l.stop()
		}
	})
}

// haveStopped tells that the program answers nowhere any more.
func (l *listeners) haveStopped() bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.running.Err() != nil
}

// enter counts one that somebody else has begun. Its context ends with the program too.
func (l *listeners) enter(ctx context.Context) (until context.Context, end func()) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.atWork.Add(1)
	until, stop := context.WithCancel(ctx)
	forget := context.AfterFunc(l.running, stop)
	if l.running.Err() != nil {
		// It has stopped already, and a round could begin before the function hears of it.
		stop()
	}
	return until, func() {
		forget()
		stop()
		l.atWork.Add(-1)
	}
}

// line is what the log says of a listener.
func line(ctx context.Context, level slog.Level, method *Method, event, says string, more ...any) {
	slog.Log(ctx, level, says, append([]any{"part", "unisono/listen", "method", method.Path, "event", event}, more...)...)
}
