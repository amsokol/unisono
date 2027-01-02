package unisono

import (
	"context"
	"fmt"
	"log/slog"
	"time"
)

// WithEventStreams lets so many agents at once hear [events] over a stream of MCP, `events/stream`, and tells them of it.
// Without it, or with 0, an agent can only ask for them, `events/poll`. The components do nothing for it.
//
// The program asks in place of the agent: every 5 seconds it calls the method that tells the event, in the name of the
// agent and through all extensions, and what is new goes into the stream. When the token of the agent has run out, the
// stream ends, and the agent comes again with a new one and goes on where it was, also at another copy of the program.
//
// A stream takes no place of a call: see [WithCallsAtOnce]. Each of its questions takes one while it is answered, only when
// it is free, and all of them together no more than a quarter. An agent above the number is told so, and the stream of one
// that reads nothing for the longest time of a call ends. A proxy before the program needs a route for them, as for a
// method that streams: the header `Mcp-Method` says `events/stream`.
//
// [events]: https://modelcontextprotocol.io/extensions/events/overview
func WithEventStreams(most int) Option {
	return func(program *Program) error {
		if most < 0 {
			return fmt.Errorf("a program cannot have %d streams of events", most)
		}
		program.agents = make(chan struct{}, most)
		return nil
	}
}

// eventStreams are what one message of an agent needs to open a stream.
type eventStreams struct {
	*Program

	// begins is told when the message has become a stream: it is a call no more.
	begins func()
}

func (e *eventStreams) Most() int { return cap(e.agents) }

// Begin counts a stream apart from those of the components, for the limit. It is waited for as they are when the program
// stops.
func (e *eventStreams) Begin(ctx context.Context) (context.Context, func(), bool) {
	select {
	case e.agents <- struct{}{}:
	default:
		slog.WarnContext(ctx, "as many agents hear events over a stream as may do so, and another one has come", "part", "unisono/places")
		return ctx, nil, false
	}
	e.streams.calls.Add(1)
	e.begins()
	again := lasts(ctx)
	// Each question begins a chain of calls of its own, and has a place of its own.
	ctx = context.WithValue(ctx, traceKey{}, nil)
	ctx = context.WithValue(ctx, arrivalKey{}, nil)
	return ctx, func() {
		again()
		e.streams.calls.Add(-1)
		<-e.agents
	}, true
}

// Ask lets a question have a place that nobody else needs, and the time of a call for which nobody says another one.
func (e *eventStreams) Ask(ctx context.Context) (context.Context, func(), bool) {
	held := e.places.toAsk()
	if held == nil {
		return ctx, nil, false
	}
	ctx, end := context.WithTimeout(ctx, e.bounds.usually)
	return context.WithValue(ctx, arrivalKey{}, &arrival{held: held}), func() {
		end()
		held.leave()
	}, true
}

func (e *eventStreams) ToTake() time.Duration { return e.bounds.atMost }

// Stops is closed when nothing more comes from other programs. An agent comes again with its mark, and so its stream need
// not wait for what is still published.
func (e *eventStreams) Stops() <-chan struct{} { return e.ends.hearing.Done() }
