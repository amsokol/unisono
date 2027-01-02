package unisono

import (
	"errors"
	"fmt"
	"time"
)

// bounds are the times and sizes that a program can set.
type bounds struct {
	// usually is how long a call may take when whoever calls does not say it, and atMost how long whatever they say.
	usually, atMost time.Duration
	// toFinish is how long the calls that have begun may still take when the program stops, and toRest how long a
	// connection stays without a call.
	toFinish, toRest time.Duration
	// message is how many bytes a message may have, one that comes and the answer of a neighbour, and messageOverMCP
	// how many one of MCP may have.
	message, messageOverMCP int
}

// By itself a program has these.
var usual = bounds{
	usually: 30 * time.Second, atMost: time.Minute, toFinish: 20 * time.Second, toRest: 100 * time.Second,
	message: 4 << 20, messageOverMCP: 1 << 20,
}

// WithCallsAtOnce answers at most so many calls at once instead of 100. Others wait, as long as [WithTimeToWait] has
// it, and are then told to try again later. A call has its place from when it has arrived as a whole until its work has
// ended, also when nobody waits for it any more. One of a neighbour in the same program needs none.
//
// A stream to another program takes none of them. Of those there may be 1000 at once, and one more is refused,
// `unavailable`. For agents that hear events over a stream there is [WithEventStreams].
func WithCallsAtOnce(most int) Option {
	return func(program *Program) error {
		if most < 1 {
			return fmt.Errorf("a program that answers %d calls at once answers none", most)
		}
		program.places.free = make(chan struct{}, most)
		return nil
	}
}

// WithTimeForACall gives a call so much time when its caller does not say how long they wait, instead of 30 seconds,
// and no call more than atMost, instead of 60, whatever they say. It begins when the call begins to arrive, and the
// wait for a place is a part of it.
//
// The work of a change has a time of its own from its place on, because it is carried to its end also when nobody waits
// any more: what its caller gives it, but no less than the first of the two.
//
// A call to a neighbour from outside of any call, such as a job of the night, has atMost too, unless its context has
// another end. A longer one helps only when the neighbour allows it: its program has such a longest time too.
//
// A method that streams has the first of the two to begin its answers, and whoever listens atMost to take one of them. The
// stream itself has no end.
func WithTimeForACall(usually, atMost time.Duration) Option {
	return func(program *Program) error {
		if usually <= 0 || usually > atMost {
			return fmt.Errorf("WithTimeForACall takes first the time for a call whose caller names none, and then the "+
				"longest that any may take, and these are %s and %s", usually, atMost)
		}
		program.bounds.usually, program.bounds.atMost = usually, atMost
		return nil
	}
}

// WithTimeToWait lets a call wait for its place for so long instead of 10 seconds, when the program answers as many as
// it may. After it the caller is told to try again later, and with zero at once.
func WithTimeToWait(most time.Duration) Option {
	return func(program *Program) error {
		if most < 0 {
			return fmt.Errorf("nobody can wait for a place for %s", most)
		}
		program.places.toWait = most
		return nil
	}
}

// WithTimeToFinish gives the calls that have begun, the subscribers and the streams so much time to finish when
// [Program.Serve] is told to stop, instead of 20 seconds. Then they are broken off. Whoever sends only a part of a call,
// does not take the answer or has gone from HTTP/2 without a word holds up the end for up to so long, when no proxy keeps
// them off. What runs the program, such as Kubernetes or systemd, waits for its end for some time too and then kills it:
// tell it a longer one than this.
func WithTimeToFinish(most time.Duration) Option {
	return func(program *Program) error {
		if most < 0 {
			return fmt.Errorf("no call can finish in %s", most)
		}
		program.bounds.toFinish = most
		return nil
	}
}

// WithTimeToRest lets a connection to [Program.Serve] stay without a call for so long instead of 100 seconds, and gives
// the head of a call as much to arrive. While the program works on a call of it, it stays.
//
// Whoever keeps connections for their next call has to give them up before this, or loses a call with one now and then,
// `unavailable`. [Program.At] keeps them for 90 seconds, and so do many other clients: less than that is for a program
// which none of them calls. A gateway has a time of its own.
func WithTimeToRest(most time.Duration) Option {
	return func(program *Program) error {
		if most <= 0 {
			return fmt.Errorf("a connection that rests for %s cannot bring a call", most)
		}
		program.bounds.toRest = most
		return nil
	}
}

// errNoSize refuses what is no size of a message.
var errNoSize = errors.New("the largest message cannot have less than no bytes")

// WithLargestMessage takes messages of up to so many bytes instead of 4 MiB: calls, over whatever protocol they come,
// and answers of neighbours. A larger one is refused, `resource_exhausted`, and zero lets nothing through but a call
// without an input. What a method answers is not held to it here, but by whoever has called.
//
// A call that arrives, or waits for its place, takes memory for its message, and there may be one or more of them on
// each connection. One of many small parts takes more when it is read: eight times as much, or 32 MiB when that is
// more. Beyond it the message is refused too.
func WithLargestMessage(bytes int) Option {
	return func(program *Program) error {
		if bytes < 0 {
			return errNoSize
		}
		program.bounds.message = bytes
		return nil
	}
}

// WithLargestMessageOverMCP takes messages of MCP of up to so many bytes instead of 1 MiB. What is made of its JSON may
// take a hundred times as much memory, for each of the calls that are answered at once. What is in it for the method is
// held to [WithLargestMessage] too.
func WithLargestMessageOverMCP(bytes int) Option {
	return func(program *Program) error {
		if bytes < 0 {
			return errNoSize
		}
		program.bounds.messageOverMCP = bytes
		return nil
	}
}
