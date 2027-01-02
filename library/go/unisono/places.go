package unisono

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
)

// places say how many calls a program answers at once, and others how many streams. Each takes memory, and one whose caller
// has hung up may still be at work, so connections cannot be counted instead.
type places struct {
	// what they are for: "calls" or "streams".
	what string
	// free has room for as many as there are.
	free chan struct{}
	// asking has room for the questions of all streams of events: a part of the places. The rest is for those who wait for
	// an answer.
	asking chan struct{}
	// toWait is how long a call waits until one is free.
	toWait time.Duration
	// calls counts those at work, also those that have no place, and atWork also what was published and is not done yet.
	calls, atWork atomic.Int64
}

// A place is taken by a call, for as long as anything of it is at work.
type place struct {
	of *places
	// isOne is not so for a call from inside of the program: the one that needs its answer may have the last place.
	isOne bool
	// isAsked is so for what the program asks for an agent: nobody waits for it when the program stops.
	isAsked bool
	holders atomic.Int64
}

// forAgents is which part of the places may have what the program asks for its agents.
const forAgents = 4

type placeKey struct{}

func (p *places) give(isOne bool) *place {
	given := &place{of: p, isOne: isOne}
	given.holders.Store(1)
	p.calls.Add(1)
	p.atWork.Add(1)
	return given
}

// take gives a place to a call that has arrived as a whole. One that has not takes none: whoever sends slowly would
// keep the others out.
func (p *places) take(ctx context.Context) (*place, error) {
	select {
	case p.free <- struct{}{}:
	default:
		slog.WarnContext(ctx, fmt.Sprintf("the program answers as many %s as it can, and another one has come", p.what), "part", "unisono/places")
		given := time.NewTimer(p.toWait)
		defer given.Stop()
		select {
		case p.free <- struct{}{}:
		case <-ctx.Done():
			return nil, tooLate(ctx)
		case <-given.C:
			return nil, connect.Errorf(connect.CodeUnavailable, "The program answers as many %s as it can. Try again later.", p.what)
		}
	}
	return p.give(true), nil
}

// toAsk is for what the program asks by itself for an agent. It stands back: there is none when whoever waits for an
// answer would have to wait for it.
func (p *places) toAsk() *place {
	select {
	case p.asking <- struct{}{}:
	default:
		return nil
	}
	select {
	case p.free <- struct{}{}:
	default:
		<-p.asking
		return nil
	}
	given := &place{of: p, isOne: true, isAsked: true}
	given.holders.Store(1)
	p.atWork.Add(1)
	return given
}

// beside is for a call from inside of the program that belongs to no other.
func (p *places) beside() *place { return p.give(false) }

// also lets one more part of the same call hold it. A part that begins when all the others have ended, such as what a
// goroutine asks after its call, belongs to that call no more.
func (p *place) also() *place {
	for holders := p.holders.Load(); holders > 0; holders = p.holders.Load() {
		if p.holders.CompareAndSwap(holders, holders+1) {
			return p
		}
	}
	return p.of.beside()
}

// leave is asked once by each part that holds it.
func (p *place) leave() {
	if p != nil && p.holders.Add(-1) == 0 {
		if p.isOne {
			<-p.of.free
		}
		if p.isAsked {
			<-p.of.asking
		} else {
			p.of.calls.Add(-1)
		}
		p.of.atWork.Add(-1)
	}
}

// tooLate is what a caller is told whose time was over, or who had gone, before the work began.
func tooLate(ctx context.Context) *connect.Error {
	if errors.Is(whyOver(ctx), context.DeadlineExceeded) {
		return connect.NewError(connect.CodeDeadlineExceeded, "The time for the call was over before it began. Nothing was done.")
	}
	return over(ctx)
}
