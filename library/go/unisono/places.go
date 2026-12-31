package unisono

import (
	"context"
	"errors"
	"log/slog"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
)

// places say how many calls a program answers at once. Each takes memory, and one whose caller has hung up may still
// be at work, so connections cannot be counted instead.
type places struct {
	// free has room for as many as there are.
	free chan struct{}
	// toWait is how long a call waits until one is free.
	toWait time.Duration
}

// A place is taken by a call, for as long as anything of it is at work. A call from inside of the program has none,
// nil: the one that needs its answer may have the last place.
type place struct {
	of      *places
	holders atomic.Int64
}

type placeKey struct{}

// take gives a place to a call that has arrived as a whole. One that has not takes none: whoever sends slowly would
// keep the others out.
func (p *places) take(ctx context.Context) (*place, error) {
	select {
	case p.free <- struct{}{}:
	default:
		slog.WarnContext(ctx, "the program answers as many calls as it can, and another one waits", "part", "unisono/places")
		given := time.NewTimer(p.toWait)
		defer given.Stop()
		select {
		case p.free <- struct{}{}:
		case <-ctx.Done():
			return nil, tooLate(ctx)
		case <-given.C:
			return nil, connect.NewError(connect.CodeUnavailable, "The program answers as many calls as it can. Try again later.")
		}
	}
	taken := &place{of: p}
	taken.holders.Store(1)
	return taken, nil
}

// also lets one more part of the same call hold it. What begins when all the others have ended, such as what a
// goroutine asks after its call, is no part of that call any more.
func (p *place) also() *place {
	if p == nil {
		return nil
	}
	for holders := p.holders.Load(); holders > 0; holders = p.holders.Load() {
		if p.holders.CompareAndSwap(holders, holders+1) {
			return p
		}
	}
	return nil
}

// leave is asked once by each part that holds it.
func (p *place) leave() {
	if p != nil && p.holders.Add(-1) == 0 {
		<-p.of.free
	}
}

// tooLate is what a caller is told whose time was over, or who had gone, before the work began.
func tooLate(ctx context.Context) *connect.Error {
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return connect.NewError(connect.CodeDeadlineExceeded, "The time for the call was over before it began. Nothing was done.")
	}
	return ended(ctx.Err())
}
