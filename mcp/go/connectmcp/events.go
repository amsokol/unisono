package connectmcp

import (
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"math"
	"slices"
	"time"

	"connectrpc.com/connect/v2"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// What has happened are events of MCP: https://modelcontextprotocol.io/extensions/events/overview. The component keeps
// what it tells, and here nothing is kept: the cursor of a client is the mark that the method has given. So every
// program that offers the event can go on, also one that was started after the last question.

const (
	// limitKey is where the description of an event says how many come at once, at most: in `_meta`.
	limitKey = "io.github.amsokol.unisono/limit"
	// ofEvents is the name of the extension of MCP.
	ofEvents = "io.modelcontextprotocol/events"
	// pollAgain is after how long a client asks again. A person who waits for the news still finds it quick, and a component
	// has a question of each subscription only so often.
	pollAgain = 5 * time.Second
	// byPoll and byStream are the ways in which an agent hears of an event, as MCP calls them: it asks, or the server asks
	// in its place and keeps a connection open. The description does not say them, for they are the same for each event.
	byPoll, byStream = "poll", "push"
)

// The errors that MCP has for events.
const (
	codeNoSuchEvent  = -32023
	codeForbidden    = -32024
	codeExhausted    = -32025
	codeNoSuchManner = -32026
)

// An event is one as its description tells it.
type event struct {
	// All of it, for `events/list`. What stands inside stays as it is written: a schema has the order of the contract.
	described map[string]json.RawMessage
	name      string
	// What an agent can choose by.
	input *schema
	// The path of the method that tells the event.
	method string
	// How many the method gives at once, at most.
	limit uint32
}

// readEvent reads what protoc-gen-unisono has written, or says why it is not that.
func readEvent(described json.RawMessage) (*event, error) {
	var read struct {
		Name        string                     `json:"name"`
		InputSchema *schema                    `json:"inputSchema"`
		Meta        map[string]json.RawMessage `json:"_meta"`
	}
	refused := func(why string) (*event, error) {
		return nil, fmt.Errorf("the description of the events cannot be read: %s", why)
	}
	if err := json.Unmarshal(described, &read); err != nil {
		return refused(err.Error())
	}
	one := &event{name: read.Name, input: read.InputSchema}
	switch {
	case read.Name == "":
		return refused("one has no name")
	case read.InputSchema == nil:
		return refused(read.Name + " does not say what it can be chosen by")
	case json.Unmarshal(read.Meta[methodKey], &one.method) != nil || one.method == "":
		return refused(read.Name + " does not name its method")
	case json.Unmarshal(read.Meta[limitKey], &one.limit) != nil || one.limit == 0:
		return refused(read.Name + " does not say how many come")
	}
	if err := json.Unmarshal(described, &one.described); err != nil {
		return refused(err.Error())
	}
	return one, nil
}

// addEvents answers what a client asks for events. They are there since 2026-07-28, and whoever speaks an older MCP
// hears that there is no such method.
func (o *offer) addEvents(to *mcp.Server) error {
	var failed []error
	for method, manner := range map[string]string{
		"events/list": "", "events/poll": byPoll, "events/stream": byStream, "events/subscribe": "webhook", "events/unsubscribe": "webhook",
	} {
		failed = append(failed, mcp.AddReceivingCustomMethod(to, method, func(ctx context.Context, _ *mcp.ServerSession, asked *params) (*answer, error) {
			switch {
			case senderOf(ctx).isOlder():
				return nil, &jsonrpc.Error{Code: jsonrpc.CodeMethodNotFound, Message: "There is no such method."}
			case manner == "":
				return o.listEvents(ctx)
			default:
				return o.tellEvent(ctx, asked, manner)
			}
		}))
	}
	return errors.Join(failed...)
}

func (o *offer) listEvents(ctx context.Context) (*answer, error) {
	seen, err := shown(ctx, o.events, func(one *event) []string { return []string{one.method} })
	if err != nil {
		return nil, err
	}
	all := make([]map[string]any, 0, len(seen))
	for _, one := range seen {
		told := map[string]any{}
		for name, value := range one.described {
			told[name] = value
		}
		told["delivery"] = waysOf(ctx)
		all = append(all, told)
	}
	return complete(map[string]any{"events": all}), nil
}

// waysOf gives the ways in which whoever has sent the message can hear of an event.
func waysOf(ctx context.Context) []string {
	if eventStreamsOf(ctx) == nil {
		return []string{byPoll}
	}
	return []string{byPoll, byStream}
}

// tellEvent answers what has happened, and lets a stream begin with that.
func (o *offer) tellEvent(ctx context.Context, asked *params, manner string) (*answer, error) {
	name, err := asked.about(ctx, "name", "the name of the event")
	if err != nil {
		return nil, err
	}
	at := slices.IndexFunc(o.events, func(one *event) bool { return one.name == name })
	if at < 0 {
		return nil, &jsonrpc.Error{Code: codeNoSuchEvent, Message: "There is no such event.", Data: json.RawMessage(`{"kind":"event"}`)}
	}
	if !slices.Contains(waysOf(ctx), manner) {
		return nil, &jsonrpc.Error{
			Code: codeNoSuchManner, Message: "The event is not delivered in this way. events/list says in which it is.",
			Data: json.RawMessage(`{"feature":"deliveryMode","value":"` + manner + `"}`),
		}
	}
	from, err := readPoll(o.events[at], asked)
	if err != nil {
		return nil, err
	}
	quiet, err := readQuiet(asked)
	if manner == byPoll {
		quiet, err = 0, nil
	}
	if err != nil {
		return nil, err
	}
	// Whoever may not hear of it is told so before there is a stream.
	said, why := from.ask(ctx, o)
	if why != nil {
		return nil, why.told()
	}
	if refused, held := ctx.Value(refusalKey{}).(*refusal); manner == byStream && held {
		// The answer of the SDK is thrown away: see refuseStrangers.
		refused.goesOn(&stream{
			of: o, streams: eventStreamsOf(ctx), poll: *from, quiet: quiet, first: said, header: senderOf(ctx).header.Clone(),
		})
	}
	return said.answer(), nil
}

// A poll is one question of a client for what has happened.
type poll struct {
	*event

	// What the agent has chosen, and what is wrong with it.
	chosen map[string]json.RawMessage
	wrong  string
	// Where it has got to. Without one it begins now.
	cursor *string
	// Of what is older it does not want to hear.
	oldest time.Time
	// How many events it gets at once.
	most uint32
}

func readPoll(of *event, asked *params) (*poll, error) {
	from := &poll{event: of, most: of.limit}
	var maxAge, maxEvents *uint64
	if err := cmp.Or(
		asked.read("arguments", &from.chosen), asked.read("cursor", &from.cursor),
		asked.read("maxAgeMs", &maxAge), asked.read("maxEvents", &maxEvents),
	); err != nil {
		return nil, err
	}
	if maxEvents != nil && *maxEvents == 0 {
		return nil, invalid("maxEvents is not what it has to be.")
	}
	if maxEvents != nil && *maxEvents < uint64(of.limit) {
		from.most = uint32(*maxEvents)
	}
	// What is larger lies before all time.
	if maxAge != nil && *maxAge <= math.MaxInt64/uint64(time.Millisecond) {
		from.oldest = time.Now().Add(-time.Duration(*maxAge) * time.Millisecond)
	}
	if from.chosen != nil {
		from.wrong = of.input.unknownField(asked.fields["arguments"])
	}
	return from, nil
}

// ask asks the method what has happened since the cursor.
func (p *poll) ask(ctx context.Context, of *offer) (*news, *unanswered) {
	after := p.cursor
	said, refused := p.askAfter(ctx, of, after)
	if after != nil && refused != nil && refused.Code() == connect.CodeOutOfRange {
		// Nobody knows any more what came after it. So the client goes on from now.
		after = nil
		said, refused = p.askAfter(ctx, of, after)
	}
	if refused != nil {
		return nil, &unanswered{refused.Code(), text(refused)}
	}
	return p.told(after, said)
}

// askAfter asks the method what has happened after this mark.
func (p *poll) askAfter(ctx context.Context, of *offer, after *string) (json.RawMessage, *connect.Error) {
	input := maps.Clone(p.chosen)
	if input == nil {
		input = map[string]json.RawMessage{}
	}
	for name, value := range map[string]any{"limit": p.most, "after": after} {
		text, err := json.Marshal(value)
		if err != nil {
			return nil, connect.NewError(connect.CodeInternal, "")
		}
		input[name] = text
	}
	if after == nil {
		delete(input, "after")
	}
	question, err := json.Marshal(input)
	if err != nil {
		return nil, connect.NewError(connect.CodeInternal, "")
	}
	stream := &serverStream{codec: fromAgents, input: question, wrong: p.wrong}
	if said := of.ask(ctx, of.methods[p.method], stream); said != nil {
		return nil, said
	}
	return stream.output.Bytes(), nil
}

// told gives what the method has answered, for the client. After is where it was asked to go on: when that is not where
// the client was, the client has missed something. It says why, when the answer is not what the contract promises: an
// event that was passed over nobody would ever hear of.
func (p *poll) told(after *string, said json.RawMessage) (*news, *unanswered) {
	without := func(what string) (*news, *unanswered) {
		return nil, &unanswered{connect.CodeInternal, p.method + " has answered without " + what + "."}
	}
	cursor := at(said, "mark")
	if cursor == "" {
		return without("mark")
	}
	var answered struct {
		Events []json.RawMessage `json:"events"`
	}
	if json.Unmarshal(said, &answered) != nil {
		return without("a list of events")
	}
	all := answered.Events
	if after == nil {
		// Whoever begins now does not hear of what was before.
		all = nil
	}
	if len(all) > 0 && *after == cursor {
		// It would ask on from there, and hear of the same for ever.
		return without("a new mark, although there are events")
	}
	if len(all) > int(p.most) {
		return without("heeding limit")
	}
	found := &news{
		events: make([]map[string]any, 0, len(all)), before: cursor, cursor: cursor, truncated: after != p.cursor, hasMore: len(all) == int(p.most),
	}
	if after != nil {
		found.before = *after
	}
	for _, one := range all {
		id, happened := at(one, "eventId"), at(one, "happenedAt")
		if id == "" {
			return without("eventId")
		}
		if happened == "" {
			return without("happenedAt")
		}
		when, err := time.Parse(time.RFC3339, happened)
		if err != nil {
			return without("a time")
		}
		if when.Before(p.oldest) {
			found.truncated = true
			continue
		}
		found.events = append(found.events, map[string]any{"eventId": id, "name": p.name, "timestamp": happened, "data": one})
	}
	return found, nil
}

// The news are what a client hears of one answer of the method.
type news struct {
	events []map[string]any
	// Where it stands before these events, and where behind all of them.
	before, cursor string
	// Something that it has not heard of is not among them.
	truncated bool
	// The method has given as many as it was asked for.
	hasMore bool
}

// answer is the one to `events/poll`.
func (n *news) answer() *answer {
	return complete(map[string]any{
		"events": n.events, "cursor": n.cursor, "truncated": n.truncated, "hasMore": n.hasMore, "nextPollMs": pollAgain.Milliseconds(),
	})
}

// A question is unanswered by an error of the method, or by an answer that is not what the contract promises.
type unanswered struct {
	code connect.Code
	why  string
}

// isForGood tells whether whoever asks again hears the same.
func (u *unanswered) isForGood() bool {
	return u.code == connect.CodePermissionDenied || u.code == connect.CodeNotFound || u.code == connect.CodeInvalidArgument
}

// told is the error for the client.
func (u *unanswered) told() *jsonrpc.Error {
	switch u.code { //nolint:exhaustive // Of all others the client asks again, and perhaps it is told then.
	case connect.CodePermissionDenied:
		return &jsonrpc.Error{Code: codeForbidden, Message: u.why}
	case connect.CodeNotFound, connect.CodeInvalidArgument:
		// What the agent has chosen by is not there, or is not good.
		return invalid(u.why)
	default:
		return broken(u.why)
	}
}
