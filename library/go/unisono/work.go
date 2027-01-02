package unisono

import (
	"context"
	"log/slog"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
)

// The work of a call, and what becomes of it when nobody waits for the answer any more. Go stops no goroutine, so the
// work has one of its own, and whoever calls hears in time that it takes too long, also when it does not look at its
// context.

type hungUpKey struct{}

// HungUp is closed when nobody waits for the answer of a call any more: whoever called has hung up, or waited no
// longer. The context of a method that changes something does not end with that, because its work is carried to its
// end. One that takes long can stop where it is safe:
//
//	select {
//	case <-unisono.HungUp(ctx):
//		return nil, connect.NewError(connect.CodeCanceled, "Nobody waits for it.")
//	default:
//	}
//
// The context of a method that only reads, and that of one that streams, ends by itself then.
func HungUp(ctx context.Context) <-chan struct{} {
	if gone, changes := ctx.Value(hungUpKey{}).(<-chan struct{}); changes {
		return gone
	}
	return ctx.Done()
}

// timeOfAChange gives the work of a change its context. It is carried to its end also when nobody waits for it any
// more: otherwise the data would stay as they were when the connection broke. Whoever calls says how long they wait,
// and not how long the work may take.
func (p *Program) timeOfAChange(ctx context.Context) (context.Context, context.CancelFunc) {
	left := p.bounds.usually
	if until, limited := ctx.Deadline(); limited {
		left = max(left, time.Until(until))
	}
	inside := context.WithValue(context.WithoutCancel(ctx), hungUpKey{}, ctx.Done())
	return context.WithTimeout(inside, left)
}

// aWhile is how long work may go on after its time before the log says so. What looks at its context ends sooner.
const aWhile = time.Second

// saysLate writes it down when work has not ended a while after its context has.
func saysLate(ctx context.Context, path string, done <-chan struct{}) (forget func() bool) {
	return context.AfterFunc(ctx, func() {
		select {
		case <-done:
		case <-time.After(aWhile):
			slog.WarnContext(ctx, "the work of a call goes on after its time, and keeps its place", "part", "unisono/work", "method", path)
		}
	})
}

// carryOut lets this do its work in the place of the call, and waits for it for as long as whoever calls does. It tells
// whether the work has ended. When whoever calls has gone before, told hears how it does.
func carryOut[Answer any](
	ctx, inside context.Context, end context.CancelFunc, path string, held *place, told func(*connect.Error),
	work func() (Answer, *connect.Error),
) (Answer, *connect.Error, bool) {
	var none, answer Answer
	// It stays so when the logic ends its goroutine, as a test does that fails there.
	said, done := broke(), make(chan struct{})
	// The first of the two to come, the end of the work or that of the waiting, leaves the last word to the other.
	var first atomic.Bool
	forget := saysLate(inside, path, done)
	go func() {
		defer func() {
			forget()
			if !first.CompareAndSwap(false, true) && told != nil {
				told(said)
			}
			end()
			held.leave()
			close(done)
		}()
		answer, said = work()
	}()
	select {
	case <-done:
	case <-ctx.Done():
		if first.CompareAndSwap(false, true) {
			return none, over(ctx), false
		}
		<-done
	}
	return answer, said, true
}
