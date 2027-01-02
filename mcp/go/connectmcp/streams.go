package connectmcp

import (
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"net/http"
	"time"

	"connectrpc.com/connect/v2"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
)

// An agent keeps a connection open, and what has happened comes into it: `events/stream`. It is polling too, only that
// the handler asks the method in the place of the agent, with what the agent has sent. So nothing is kept here either but
// the mark, which goes with each message, and the agent goes on with it at any copy of the program.

// EventStreams is what a framework that runs the handler gives to one message of an agent, so that it may open a stream
// over which the agent hears events: `events/stream`. See [WithEventStreams]. It is for such a framework alone, and no part
// of what this package promises: a later version may ask for more.
type EventStreams interface {
	// Most is how many streams there may be at once.
	Most() int
	// Begin lets one more begin, and false is for none. ctx is that of the message, and what comes back is the one in which
	// the questions of the stream are asked: what belongs to the message alone, such as its place or its time, is no more in
	// it. ends is called when the stream has ended.
	Begin(ctx context.Context) (inside context.Context, ends func(), may bool)
	// Ask gives a question of the stream the context in which the method is called, and false when it has to wait. ends is
	// called when it is answered.
	Ask(ctx context.Context) (inside context.Context, ends func(), may bool)
	// ToTake is how long an agent may take to read a message.
	ToTake() time.Duration
	// Stops is closed when all streams have to end. The agents come again, and go on where they were.
	Stops() <-chan struct{}
}

type eventStreamsKey struct{}

// WithEventStreams lets an agent hear events over a stream too, and tells it so in the list of the events. Without it an
// agent can only ask for them, `events/poll`. Every 5 seconds the method that tells the event is called in the name of the
// agent, through all interceptors of the server, and what is new goes into the stream. As [EventStreams] it is for a
// framework alone.
func WithEventStreams(ctx context.Context, streams EventStreams) context.Context {
	return context.WithValue(ctx, eventStreamsKey{}, streams)
}

func eventStreamsOf(ctx context.Context) EventStreams {
	streams, _ := ctx.Value(eventStreamsKey{}).(EventStreams)
	return streams
}

const (
	// shortestQuiet and longestQuiet are the shortest and the longest time without a message that an agent can ask for, and
	// the longer one is what it has when it does not ask. What stands in between closes a silent connection after a minute
	// or so.
	shortestQuiet, longestQuiet = 5 * time.Second, 30 * time.Second
	// noPlace is after how long a question is tried again for which there was no place.
	noPlace = time.Second
	// subscription is under what each message of a stream names the question that has opened it.
	subscription = "io.modelcontextprotocol/subscriptionId"
)

// A stream is one that an agent has asked for, and whose first question is answered.
type stream struct {
	of      *offer
	streams EventStreams
	poll    poll
	// quiet is how long it says nothing at most.
	quiet time.Duration
	// first is what is the first to come into it, and header that of the message that has opened it.
	first  *news
	header http.Header

	to http.ResponseWriter
	// id is that of the message that has opened it.
	id json.RawMessage
	// said is when the agent has heard something for the last time.
	said time.Time
}

// readQuiet reads how long the stream may be silent.
func readQuiet(asked *params) (time.Duration, error) {
	var wish *uint64
	if err := asked.read("heartbeatMs", &wish); err != nil || wish == nil {
		return longestQuiet, err
	}
	most := uint64(longestQuiet / time.Millisecond)
	return max(time.Duration(min(*wish, most))*time.Millisecond, shortestQuiet), nil
}

// goOn begins the stream in the place of the answer that the SDK has given, and goes on until the agent hangs up, hears
// no more of the event, or has to come again. A question that is not answered by then ends with the request.
func (s *stream) goOn(ctx context.Context, answer []byte) {
	var given struct {
		ID json.RawMessage `json:"id"`
	}
	if json.Unmarshal(answer, &given) != nil || given.ID == nil {
		// The agent has hung up, and the SDK has answered nothing.
		return
	}
	s.id = given.ID
	// Each question begins a chain of calls of its own, and has a time of its own.
	for _, ofTheMessage := range []string{traceParent, traceState, timeoutHeader} {
		s.header.Del(ofTheMessage)
	}
	// Of the message nothing else stays. It may be large, and the stream lasts for days.
	ctx = context.WithValue(ctx, senderKey{}, &sender{header: s.header})
	ctx, ends, may := s.streams.Begin(ctx)
	if !may {
		s.to.Header().Set("Content-Type", "application/json")
		_, _ = s.to.Write(wire(map[string]any{"id": s.id, "error": exhausted(s.streams.Most())}))
		return
	}
	defer ends()
	for name, value := range map[string]string{
		"Content-Type": "text/event-stream", "Cache-Control": "no-cache", "X-Accel-Buffering": "no",
	} {
		s.to.Header().Set(name, value)
	}
	if s.tell(ctx) != nil {
		return
	}
	_ = s.writes(map[string]any{
		"id": s.id, "result": map[string]any{"resultType": "complete", "_meta": map[string]any{subscription: s.id}},
	})
}

// tell gives the agent what is new, on and on. It comes back when the stream has to end, and with an error when nobody
// reads it any more.
func (s *stream) tell(ctx context.Context) error {
	first := s.first
	s.first = nil
	if err := s.opens(first); err != nil {
		return err
	}
	pause, err := s.hears(first)
	for isTold := false; err == nil; {
		asked := s.asks(ctx, pause)
		var said *reply
		if said, err = s.waits(ctx, asked); err != nil || said == nil {
			return err
		}
		pause = pollAgain
		switch why := said.why; {
		case why == nil:
			isTold = false
			if said.truncated {
				if err := s.opens(said.news); err != nil {
					return err
				}
			}
			pause, err = s.hears(said.news)
		case why.code == connect.CodeUnauthenticated:
			// They come again with a new token, or hear then where to get one.
			return nil
		case why.isForGood():
			return s.says("terminated", map[string]any{"error": why.told()})
		case !isTold:
			// Until it is over nothing new is to be said of it.
			isTold = true
			err = s.says("error", map[string]any{"error": why.told()})
		}
	}
	return err
}

// A reply is what has come of a question.
type reply struct {
	*news

	why *unanswered
}

// asks asks the method after a pause, and when there is a place for it. The stream says in the meantime that it is alive.
func (s *stream) asks(ctx context.Context, pause time.Duration) <-chan *reply {
	said, poll := make(chan *reply, 1), s.poll
	go func() {
		for ; rests(ctx, pause); pause = noPlace {
			inside, ends, may := s.streams.Ask(ctx)
			if !may {
				continue
			}
			defer ends()
			news, why := poll.ask(inside, s.of)
			said <- &reply{news, why}
			return
		}
	}()
	return said
}

// rests waits for so long, and tells whether ctx goes on.
func rests(ctx context.Context, pause time.Duration) bool {
	select {
	case <-time.After(pause):
		return true
	case <-ctx.Done():
		return false
	}
}

// waits gives the answer to a question, and none when the stream has to end before it.
func (s *stream) waits(ctx context.Context, asked <-chan *reply) (*reply, error) {
	for {
		select {
		case said := <-asked:
			return said, nil
		case <-s.streams.Stops():
			return nil, nil //nolint:nilnil // It has ended, and nothing is wrong with it.
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(time.Until(s.said.Add(s.quiet))):
			if err := s.says("heartbeat", map[string]any{"cursor": s.poll.cursor}); err != nil {
				return nil, err
			}
		}
	}
}

// opens says where the stream goes on, at its beginning and when something is missing.
func (s *stream) opens(at *news) error {
	return s.says("active", map[string]any{"cursor": at.before, "truncated": at.truncated, "heartbeatMs": s.quiet.Milliseconds()})
}

// hears gives the agent what is new, and says how long to wait then. An agent that goes on from a mark has all that was
// before it, so only the last event has the new one.
func (s *stream) hears(news *news) (time.Duration, error) {
	for place, event := range news.events {
		event = maps.Clone(event)
		event["cursor"] = news.before
		if place == len(news.events)-1 {
			event["cursor"] = news.cursor
		}
		if err := s.says("event", event); err != nil {
			return 0, err
		}
	}
	// A copy, and not a part of the news: they are not needed any more.
	cursor := news.cursor
	s.poll.cursor = &cursor
	if news.hasMore {
		return 0, nil
	}
	// It has caught up, and what comes now is new, whatever time it bears.
	s.poll.oldest = time.Time{}
	return pollAgain, nil
}

func (s *stream) says(what string, params map[string]any) error {
	params["_meta"] = map[string]any{subscription: s.id}
	return s.writes(map[string]any{"method": "notifications/events/" + what, "params": params})
}

// writes gives the agent a message of MCP, and so much time to take it.
func (s *stream) writes(message map[string]any) error {
	control := http.NewResponseController(s.to)
	_ = control.SetWriteDeadline(time.Now().Add(s.streams.ToTake()))
	if _, err := fmt.Fprintf(s.to, "data: %s\n\n", wire(message)); err != nil {
		return err
	}
	if err := control.Flush(); err != nil {
		return err
	}
	// Over HTTP/2 the stream would else end at that time, also when all is taken.
	_ = control.SetWriteDeadline(time.Time{})
	s.said = time.Now()
	return nil
}

// wire writes a message of MCP.
func wire(message map[string]any) []byte {
	message["jsonrpc"] = "2.0"
	// All that is in it has been JSON, or is a text or a number.
	text, _ := json.Marshal(message)
	return text
}

// exhausted tells that as many agents hear over a stream as may do so.
func exhausted(most int) *jsonrpc.Error {
	return &jsonrpc.Error{
		Code:    codeExhausted,
		Message: "As many agents hear over a stream as the program lets do so. Ask with events/poll, or try again later.",
		Data:    json.RawMessage(fmt.Sprintf(`{"limit":"subscriptions","max":%d}`, most)),
	}
}
