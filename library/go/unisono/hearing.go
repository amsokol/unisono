package unisono

import (
	"context"
	"log/slog"
	"math/rand/v2"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

const (
	// After an error a listener waits for the first of these, and for twice as long after each that follows, up to the
	// second.
	firstPause, longestPause = time.Second, time.Minute
	// shortestPause is the most that it waits when it finds the mark once where its work has been done already. Mostly
	// another copy of the program is at it just now.
	shortestPause = 10 * time.Millisecond
)

// hearing is a listener at work.
type hearing[Q Question, A News] struct {
	program  *Program
	own      Identity
	ask      func(context.Context, Q) (A, error)
	listener Listener[Q, A]

	method               *Method
	event, by            string
	after, limit, events protoreflect.FieldDescriptor
	// most is how many events it takes at once when all is well, and every how long it waits when there are no more.
	most  int32
	every time.Duration

	// next is how many events it asks for now.
	next int32
	// failed counts the errors one after the other.
	failed int
	// done is the mark at which the last work was done, or begun by another copy. When it still stands there, the work
	// would be done again, and stuck counts how often that was so. isRested tells that the pause for it is over.
	done     *string
	stuck    int
	isRested bool
	// begun counts the beginnings one after the other, without an answer to a question with the mark of one.
	begun int
}

// until hears until ctx ends, and gives the error with which the neighbour has refused the question itself.
func (h *hearing[Q, A]) until(ctx context.Context) error {
	ctx = h.own.During(ctx)
	// What has begun the listener may be a call, and is over long before it: each round has a place of its own.
	ctx = context.WithValue(ctx, traceKey{}, nil)
	h.next, h.failed, h.done, h.stuck, h.isRested, h.begun = h.most, 0, nil, 0, false, 0
	line(ctx, slog.LevelInfo, h.method, h.event, "it listens", "by", h.by, "limit", h.most, "every", h.every)
	defer line(ctx, slog.LevelInfo, h.method, h.event, "it listens no more", "by", h.by)
	for ctx.Err() == nil {
		pause, refused := h.round(ctx)
		if refused != nil {
			return refused
		}
		h.rests(ctx, pause)
	}
	return nil
}

func (h *hearing[Q, A]) rests(ctx context.Context, pause time.Duration) {
	if pause <= 0 {
		return
	}
	over := time.NewTimer(pause)
	defer over.Stop()
	select {
	case <-over.C:
	case <-ctx.Done():
	}
}

// round asks once, and does what comes of it. It says how long to wait until the next one.
func (h *hearing[Q, A]) round(ctx context.Context) (pause time.Duration, refused error) {
	followers, round := newFollowers(ctx, h.method.Path), &Round{Method: h.method, Event: h.event}
	said := orBroke(ctx, h.method.Path, func() error {
		for _, extension := range h.program.extensions {
			followed, ended := extension.FollowRound(ctx, round)
			followers.add(ended)
			ctx = followed
		}
		return nil
	})
	if said != nil {
		followers.ended(said)
		return h.fails(ctx, "an extension broke around a listener", said), nil
	}
	pause, failed := h.once(ctx)
	followers.ended(named(failed.orNil()))
	switch {
	case failed == nil:
		if h.failed > 0 {
			h.line(ctx, slog.LevelInfo, "it hears again")
		}
		h.failed, h.next = 0, more(h.next, h.most)
		return pause, nil
	case ctx.Err() != nil && isEnd(failed.error, problem.Find(failed.error)):
		// It was told to stop.
		return 0, nil
	case failed.isRefused:
		return 0, failed.error
	default:
		return h.fails(ctx, failed.what, failed.error), nil
	}
}

// more events come after a round that has gone well.
func more(next, most int32) int32 {
	if next > most/2 {
		return most
	}
	return next * 2
}

// failure is why a round came to nothing.
type failure struct {
	error

	what string
	// isRefused tells that the neighbour does not take the question, and never will.
	isRefused bool
}

func (f *failure) orNil() error {
	if f == nil {
		return nil
	}
	return f.error
}

// fails says so loudly, and how long to wait. The next question is for one event, so that all that stand before a bad one
// are done, and not done again with it.
func (h *hearing[Q, A]) fails(ctx context.Context, what string, why error) time.Duration {
	pause := longestPause
	if h.failed < 6 {
		pause = firstPause << h.failed
	}
	h.failed, h.next, h.done = h.failed+1, 1, nil
	h.line(ctx, slog.LevelError, what, append(saidOf(why), "again_in", pause)...)
	return pause
}

func (h *hearing[Q, A]) line(ctx context.Context, level slog.Level, says string, more ...any) {
	line(ctx, level, h.method, h.event, says, append([]any{"by", h.by}, more...)...)
}

// saidOf is what the log may say of an error: of one of Connect its code and its name, of another one the types, and never
// its words, which may quote an event.
func saidOf(why error) []any {
	said := problem.Find(why)
	if said == nil {
		return []any{"types", typesOf(why)}
	}
	return append([]any{"code", said.Code().String(), "name", ProblemName(why)}, unreached(why)...)
}

func (h *hearing[Q, A]) once(ctx context.Context) (pause time.Duration, failed *failure) {
	var after string
	if err := h.does(ctx, func(ctx context.Context) (err error) {
		after, err = h.listener.Mark(ctx)
		return err
	}); err != nil {
		return 0, &failure{error: err, what: "the listener gave no mark"}
	}
	if isSame := h.done != nil && *h.done == after; isSame || h.begun > 1 {
		if !h.isRested {
			h.isRested = true
			return h.staysAt(ctx, isSame), nil
		}
	} else {
		h.stuck = 0
	}
	h.done, h.isRested = nil, false
	if after == "" {
		return 0, h.begins(ctx, after)
	}
	news, asked, err := h.asks(ctx, after)
	switch code := connect.CodeOf(err); {
	case err == nil:
		h.begun = 0
	case code == connect.CodeOutOfRange:
		h.line(ctx, slog.LevelWarn, "the neighbour does not know any more what came after the mark, and the listener begins anew")
		return 0, h.begins(ctx, after)
	default:
		return 0, notAnswered(err)
	}
	mark, events := news.GetMark(), news.ProtoReflect().Get(h.events).List().Len()
	switch {
	case mark == "":
		return 0, noMark()
	case mark == after && events == 0:
		return h.every, nil
	}
	begun := time.Now()
	moved, failed := h.works(ctx, after, "the listener did not do its work", func(ctx context.Context) (bool, error) {
		return h.listener.Heard(ctx, after, news)
	})
	switch {
	case failed != nil:
		return 0, failed
	case !moved:
		return 0, nil
	case events > 0:
		h.line(ctx, slog.LevelInfo, "heard", "events", events, "ms", float64(time.Since(begun).Microseconds())/1000)
	}
	if events >= int(asked) {
		return 0, nil
	}
	return h.every, nil
}

// staysAt tells how long to wait when the mark still stands where the work was done. Another copy may be about to move
// it, and then it is a moment. When nobody does, as when the row for it is missing, the same work would be done for ever. And
// so it would when it begins again and again, because the neighbour does not know the mark that it has just given: each copy
// of the neighbour may have a journal of its own.
func (h *hearing[Q, A]) staysAt(ctx context.Context, isSame bool) time.Duration {
	most := longestPause
	if h.stuck < 13 {
		most = min(shortestPause<<h.stuck, longestPause)
	}
	h.stuck++
	if isSame && most >= firstPause {
		h.line(ctx, slog.LevelWarn, "the mark does not move, though the listener has done its work there", "times", h.stuck)
	}
	// Two copies that have met once shall not meet again.
	return rand.N(most) //nolint:gosec // It is no secret.
}

// begins takes the mark of now, and only then lets the listener look how things stand.
func (h *hearing[Q, A]) begins(ctx context.Context, after string) *failure {
	h.begun++
	now, err := h.question(ctx, "", 1)
	if err != nil {
		return notAnswered(err)
	}
	mark := now.GetMark()
	if mark == "" {
		return noMark()
	}
	moved, failed := h.works(ctx, after, "the listener did not begin", func(ctx context.Context) (bool, error) {
		return h.listener.Begin(ctx, after, mark)
	})
	if failed == nil && moved {
		h.line(ctx, slog.LevelInfo, "it begins with what is new from now on")
	}
	return failed
}

// asks for news, and says for how many events. While the programs are replaced, that of the neighbour may allow fewer of
// them than the contract does here, and only then a question for one is not refused.
func (h *hearing[Q, A]) asks(ctx context.Context, after string) (A, int32, error) {
	news, err := h.question(ctx, after, h.next)
	if h.next == 1 || connect.CodeOf(err) != connect.CodeInvalidArgument {
		return news, h.next, err
	}
	news, err = h.question(ctx, after, 1)
	if err == nil {
		h.most, h.next = h.next/2, 1
		h.line(ctx, slog.LevelWarn, "the neighbour does not give so many events at once", "limit", h.most)
	}
	return news, 1, err
}

func (h *hearing[Q, A]) question(ctx context.Context, after string, limit int32) (news A, err error) {
	question := proto.CloneOf(h.listener.Only)
	if !question.ProtoReflect().IsValid() {
		question, _ = question.ProtoReflect().New().Interface().(Q)
	}
	asks := question.ProtoReflect()
	if after != "" {
		asks.Set(h.after, protoreflect.ValueOfString(after))
	}
	asks.Set(h.limit, protoreflect.ValueOfInt32(limit))
	err = h.does(ctx, func(ctx context.Context) (err error) {
		news, err = h.ask(ctx, question)
		return err
	})
	return news, err
}

func notAnswered(err error) *failure {
	code := connect.CodeOf(err)
	return &failure{
		error: err, what: "the neighbour does not tell the listener what is new",
		isRefused: code == connect.CodeNotFound || code == connect.CodeInvalidArgument,
	}
}

func noMark() *failure {
	return &failure{error: connect.NewError(connect.CodeInternal, "The neighbour gave no mark."), what: "the neighbour gave no mark"}
}

// works lets the listener do something at this mark. It is carried to its end also when the listener is told to stop
// meanwhile.
func (h *hearing[Q, A]) works(
	ctx context.Context, after, what string, work func(context.Context) (bool, error),
) (moved bool, failed *failure) {
	if ctx.Err() != nil {
		return false, &failure{error: ctx.Err()}
	}
	err := h.does(context.WithValue(context.WithoutCancel(ctx), hungUpKey{}, ctx.Done()), func(ctx context.Context) (err error) {
		moved, err = work(ctx)
		return err
	})
	if err != nil {
		return false, &failure{error: err, what: what}
	}
	h.done = &after
	return moved, nil
}

// does one thing for the listener, in its time, and a panic ends nothing else.
func (h *hearing[Q, A]) does(ctx context.Context, do func(context.Context) error) (err error) {
	ctx, end := context.WithTimeout(ctx, h.program.bounds.atMost)
	defer end()
	done := make(chan struct{})
	defer close(done)
	defer context.AfterFunc(ctx, func() {
		if ctx.Err() != context.DeadlineExceeded {
			return
		}
		select {
		case <-done:
		case <-time.After(aWhile):
			h.line(ctx, slog.LevelWarn, "the work of a listener goes on after its time")
		}
	})()
	defer func() {
		if recover() != nil {
			logPanic(ctx, h.method.Path)
			err = connect.NewError(connect.CodeInternal, "The listener broke.")
		}
	}()
	return do(ctx)
}
