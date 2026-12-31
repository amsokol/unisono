package unisono

import (
	"context"
	"errors"
	"slices"
	"sync"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

// followers are all who follow one call. The last of them to begin is the first to hear of its end.
type followers struct {
	ctx   context.Context //nolint:containedctx // It lives as long as its call.
	path  string
	begun time.Time
	those []func(End)
	told  sync.Once
}

func newFollowers(ctx context.Context, path string) *followers {
	return &followers{ctx: ctx, path: path, begun: time.Now()}
}

func (f *followers) add(ended func(End)) {
	if ended != nil {
		f.those = append(f.those, ended)
	}
}

// ended tells them, the first time that it is asked. One that breaks keeps the end from nobody else.
func (f *followers) ended(said *connect.Error) { f.hear(func() End { return f.how(said) }) }

// toldByTheWork tells them how the work of a change has ended, also when its caller has gone long before.
func (f *followers) toldByTheWork(said *connect.Error) { f.hear(func() End { return End{Err: said} }) }

func (f *followers) hear(end func() End) {
	f.told.Do(func() {
		how := end()
		for _, one := range slices.Backward(f.those) {
			_ = orBroke(f.ctx, f.path, func() error { one(how); return nil })
		}
	})
}

func (f *followers) how(said *connect.Error) End {
	switch {
	case said == nil:
		return End{}
	case whyOver(f.ctx) == nil || !isOver(said.Code()):
		return End{Err: said}
	case f.isLate():
		return End{Err: ended(context.DeadlineExceeded), Stopped: true}
	default:
		return End{Err: ended(context.Canceled), Stopped: true}
	}
}

func isOver(code connect.Code) bool {
	return code == connect.CodeCanceled || code == connect.CodeDeadlineExceeded
}

// isLate tells whether it is because of the time that whoever calls waits no longer. They have begun to count
// before it is known here for how long, and on a busy machine that is more than a moment, so they may give up
// a little earlier.
func (f *followers) isLate() bool {
	until, limited := f.ctx.Deadline()
	if !limited {
		return false
	}
	moment := min(until.Sub(f.begun)/20, 50*time.Millisecond)
	return errors.Is(f.ctx.Err(), context.DeadlineExceeded) || !time.Now().Before(until.Add(-moment))
}

// named is what every transport of Connect makes of an error that is none of its own. Here it is made once, so
// that all who hear of it hear the same.
func named(err error) *connect.Error {
	if err == nil {
		return nil
	}
	if said := problem.Find(err); said != nil {
		return said
	}
	code := connect.CodeUnknown
	switch {
	case errors.Is(err, context.Canceled):
		code = connect.CodeCanceled
	case errors.Is(err, context.DeadlineExceeded):
		code = connect.CodeDeadlineExceeded
	}
	return connect.NewError(code, "").WithCause(err)
}
