package connectmcp_test

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"math"
	"net/http"
	"net/http/httptest"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

const (
	list     = "/library.v1.Orders/ListDecisions"
	decided  = "order.decided"
	ofEvents = "io.modelcontextprotocol/events"
	limit    = "io.github.amsokol.unisono/limit"
)

func isDecided() object {
	return object{
		"name": decided, "description": "An order is decided.",
		"inputSchema": object{
			"type": "object", "properties": object{"orderId": object{"type": "string", "title": "order_id"}}, "additionalProperties": false,
		},
		"payloadSchema": object{"type": "object"},
		"_meta":         object{method: list, limit: 3},
	}
}

// decides is what the generator writes of a service that has an event and no tools.
func decides(events ...any) object {
	return object{
		"services": []any{object{"name": "library.v1.Orders", "instructions": "A person decides."}}, "tools": []any{}, "events": events,
	}
}

func tells(t *testing.T, answers func(string, object) (object, error)) *component {
	t.Helper()
	return begins(t, decides(isDecided()), []string{list}, answers)
}

// polls asks for the event with these fields beside its name.
func (c *component) polls(t *testing.T, params object) object {
	t.Helper()
	asked := object{"name": decided}
	for name, value := range params {
		asked[name] = value
	}
	_, said := c.sends(t, message{method: "events/poll", names: []string{decided}, params: asked})
	return said
}

func decision(number int, happened time.Time) object {
	return object{"eventId": fmt.Sprintf("decision-%d", number), "happenedAt": happened.UTC().Format(time.RFC3339Nano)}
}

// ids are those of the events in an answer.
func ids(t *testing.T, said object) []string {
	t.Helper()
	events, isList := in(said, "result", "events").([]any)
	if !isList {
		t.Fatalf("no list of events: %v", said)
	}
	var all []string
	for _, event := range events {
		id, _ := in(event, "eventId").(string)
		all = append(all, id)
	}
	return all
}

func TestTheMethodIsAskedWhereTheClientHasGotTo(t *testing.T) {
	t.Parallel()
	now := time.Now()
	program := tells(t, always(object{"events": []any{decision(1, now)}, "mark": "8"}))
	for _, one := range []struct {
		params, input object
		hasMore       bool
	}{
		{object{}, object{"limit": 3.0}, false},
		{object{"cursor": nil, "arguments": nil, "maxEvents": nil, "maxAgeMs": nil}, object{"limit": 3.0}, false},
		{object{"cursor": "7", "arguments": object{"orderId": "a"}, "maxEvents": 2}, object{"after": "7", "orderId": "a", "limit": 2.0}, false},
		{object{"cursor": "7", "maxEvents": 1}, object{"after": "7", "limit": 1.0}, true},
		// The contract gives no more.
		{object{"cursor": "7", "maxEvents": 1000}, object{"after": "7", "limit": 3.0}, false},
		{object{"cursor": "7", "maxEvents": uint64(math.MaxUint64)}, object{"after": "7", "limit": 3.0}, false},
	} {
		said := program.polls(t, one.params)
		// Whoever begins now hears of nothing that was before.
		var expected []string
		if one.params["cursor"] != nil {
			expected = []string{"decision-1"}
		}
		result, _ := said["result"].(object)
		if !slices.Equal(ids(t, said), expected) || result["resultType"] != "complete" || result["cursor"] != "8" ||
			result["truncated"] != false || result["hasMore"] != one.hasMore || result["nextPollMs"] != 5000.0 {
			t.Errorf("%v: %v", one.params, said)
		}
		calls := program.since()
		if len(calls) != 1 || calls[0].method != list || !reflect.DeepEqual(calls[0].input, one.input) {
			t.Fatalf("%v: %v", one.params, calls)
		}
		isOfAnna(t, calls[0])
	}
	said := program.polls(t, object{"cursor": "7"})
	happened := decision(1, now)
	expected := object{"eventId": "decision-1", "name": decided, "timestamp": happened["happenedAt"], "data": happened}
	if events, _ := in(said, "result", "events").([]any); len(events) != 1 || !reflect.DeepEqual(events[0], any(expected)) {
		t.Errorf("the event: %v", events)
	}
}

// It goes on from now, and hears that something is missing.
func TestAMarkThatNobodyKnowsAnyMore(t *testing.T) {
	t.Parallel()
	tooOld := connect.NewError(connect.CodeOutOfRange, "It is too old.")
	program := tells(t, func(_ string, input object) (object, error) {
		if input["after"] != nil {
			return nil, tooOld
		}
		return object{"mark": "20"}, nil
	})
	said := program.polls(t, object{"cursor": "7", "arguments": object{"orderId": "a"}, "maxEvents": 1})
	result, _ := said["result"].(object)
	if result["cursor"] != "20" || result["truncated"] != true || result["hasMore"] != false || len(ids(t, said)) != 0 {
		t.Errorf("%v", said)
	}
	var inputs []object
	for _, call := range program.since() {
		inputs = append(inputs, call.input)
	}
	if !reflect.DeepEqual(inputs, []object{{"after": "7", "orderId": "a", "limit": 1.0}, {"orderId": "a", "limit": 1.0}}) {
		t.Errorf("it was asked %v", inputs)
	}

	// Whoever begins has no mark that could be too old, so it is asked once.
	program = tells(t, fails(tooOld))
	for calls, params := range map[int]object{1: {}, 2: {"cursor": "7"}} {
		if said := program.polls(t, params); codeIn(said) != -32603 {
			t.Errorf("%v: %v", params, said)
		}
		if came := program.since(); len(came) != calls {
			t.Errorf("%v: %v", params, came)
		}
	}
}

func TestWhatIsTooOldForTheClientIsLeftOut(t *testing.T) {
	t.Parallel()
	ago := func(back time.Duration) time.Time { return time.Now().Add(-back) }
	program := tells(t, always(object{"mark": "8", "events": []any{
		decision(1, ago(time.Hour)), decision(2, ago(time.Minute)), decision(3, ago(0)),
	}}))
	all := []string{"decision-1", "decision-2", "decision-3"}
	for _, one := range []struct {
		age      any
		expected []string
	}{
		{600_000, all[1:]},
		{7_200_000, all},
		{nil, all},
		// Before all time.
		{int64(math.MaxInt64), all},
		{uint64(math.MaxUint64), all},
	} {
		said := program.polls(t, object{"cursor": "7", "maxAgeMs": one.age})
		// The method has given as many as it was asked for, whatever became of them.
		if !slices.Equal(ids(t, said), one.expected) || in(said, "result", "truncated") != (len(one.expected) < 3) || in(said, "result", "hasMore") != true {
			t.Errorf("%v: %v", one.age, said)
		}
	}
}

func TestAnErrorSaysWhetherToAskAgain(t *testing.T) {
	t.Parallel()
	const notGood, forbidden, askAgain = -32602, -32024, -32603
	for code, number := range map[connect.Code]float64{
		connect.CodePermissionDenied:   forbidden,
		connect.CodeNotFound:           notGood,
		connect.CodeInvalidArgument:    notGood,
		connect.CodeUnavailable:        askAgain,
		connect.CodeResourceExhausted:  askAgain,
		connect.CodeDeadlineExceeded:   askAgain,
		connect.CodeInternal:           askAgain,
		connect.CodeFailedPrecondition: askAgain,
	} {
		said := tells(t, fails(connect.NewError(code, "The shop is closed."))).polls(t, object{"cursor": "7"})
		if codeIn(said) != number || in(said, "error", "message") != code.String()+": The shop is closed." {
			t.Errorf("%v: %v", code, said)
		}
	}
	stranger := tells(t, fails(connect.NewError(connect.CodeUnauthenticated, "Sign in.")))
	status, said := stranger.sends(t, message{method: "events/poll", names: []string{decided}, params: object{"name": decided}})
	if status != 401 || said["code"] != "unauthenticated" {
		t.Errorf("a stranger: %d %v", status, said)
	}
}

// It would otherwise hear of everything.
func TestAnAgentThatChoosesByWhatIsNotThereIsToldSo(t *testing.T) {
	t.Parallel()
	program := tells(t, always(object{"mark": "8"}))
	for _, name := range []string{"order", "limit", "after"} {
		said := program.polls(t, object{"cursor": "7", "arguments": object{name: "a"}})
		if codeIn(said) != -32602 || in(said, "error", "message") != `invalid_argument: There is no field "`+name+`". There are: "orderId".` {
			t.Errorf("%s: %v", name, said)
		}
		// The call passes what stands around the method, and no method runs with it.
		if calls := program.since(); len(calls) != 1 || calls[0].input != nil {
			t.Errorf("%s: %v", name, calls)
		}
	}
	if said := program.polls(t, object{"cursor": "7", "arguments": object{"order_id": "a"}}); codeIn(said) != 0 {
		t.Errorf("by the name in the contract: %v", said)
	}
}

// The contract says that they are always there. An event that was passed over nobody would ever hear of, since the
// cursor would be behind it.
func TestAnAnswerThatBreaksTheContractIsTold(t *testing.T) {
	t.Parallel()
	first := decision(1, time.Now())
	for _, one := range []struct {
		said    object
		missing string
	}{
		{object{}, "mark"},
		{object{"mark": ""}, "mark"},
		{object{"mark": 7}, "mark"},
		{object{"mark": "8", "events": "none"}, "a list of events"},
		{object{"mark": "8", "events": []any{first, object{}}}, "eventId"},
		{object{"mark": "8", "events": []any{object{"eventId": "a"}}}, "happenedAt"},
		{object{"mark": "8", "events": []any{object{"eventId": "a", "happenedAt": "soon"}}}, "a time"},
		// The client would hear of the same for ever.
		{object{"mark": "7", "events": []any{first}}, "a new mark, although there are events"},
		// It has been told how many it may give.
		{object{"mark": "8", "events": []any{first, first, first, first}}, "heeding limit"},
	} {
		said := tells(t, always(one.said)).polls(t, object{"cursor": "7", "maxAgeMs": 1})
		if codeIn(said) != -32603 || in(said, "error", "message") != list+" has answered without "+one.missing+"." {
			t.Errorf("%v: %v", one.said, said)
		}
	}
	// Nothing new, and so the same mark.
	if said := tells(t, always(object{"mark": "7"})).polls(t, object{"cursor": "7"}); in(said, "result", "cursor") != "7" {
		t.Errorf("nothing new: %v", said)
	}
}

func TestAQuestionThatCannotBeReadGoesToNoMethod(t *testing.T) {
	t.Parallel()
	program := tells(t, always(object{"mark": "8"}))
	for _, wrong := range []object{
		{"maxEvents": 0}, {"maxEvents": -1}, {"maxEvents": "many"}, {"maxAgeMs": -1}, {"cursor": 7}, {"arguments": []any{}}, {"name": nil}, {"name": ""},
	} {
		if said := program.polls(t, wrong); codeIn(said) != -32602 {
			t.Errorf("%v: %v", wrong, said)
		}
	}
	if calls := program.since(); len(calls) != 0 {
		t.Errorf("%v", calls)
	}
	// A message without anything ends itself, and not the program.
	for _, method := range []string{"events/list", "events/poll", "events/stream", "events/unsubscribe"} {
		for _, version := range []string{newest, older} {
			if status := program.sendsNothing(t, method, version); status/100 != 4 && (version == newest || status != 200) {
				t.Errorf("%s of %s without params: %d", method, version, status)
			}
		}
	}
}

// Only asking is built. Whoever wants another way hears that, and not that there is no event.
func TestAnotherWayToHearOfItIsRefused(t *testing.T) {
	t.Parallel()
	program := tells(t, always(object{"mark": "8"}))
	manners := map[string]string{"events/stream": "push", "events/subscribe": "webhook", "events/unsubscribe": "webhook"}
	for method, manner := range manners {
		_, said := program.sends(t, message{method: method, names: []string{decided}, params: object{"name": decided}})
		if codeIn(said) != -32026 || !reflect.DeepEqual(in(said, "error", "data"), any(object{"feature": "deliveryMode", "value": manner})) {
			t.Errorf("%s: %v", method, said)
		}
	}
	if calls := program.since(); len(calls) != 0 {
		t.Errorf("%v", calls)
	}
}

// Only a server with events says that it has some, and what their service is for. In which ways they are delivered it
// says itself, whatever somebody has written into the description.
func TestAnAgentLearnsWhetherThereAreEvents(t *testing.T) {
	t.Parallel()
	with, without := tells(t, always(object{"mark": "8"})), begins(t, decides(isDecided()), nil, always(object{}))
	byDove := isDecided()
	byDove["delivery"] = []any{"dove"}
	overruled := begins(t, decides(byDove), []string{list}, always(object{"mark": "8"}))
	for program, are := range map[*component]bool{with: true, overruled: true, without: false} {
		_, found := program.sends(t, message{method: "server/discover"})
		about := in(found, "result", "instructions") == "A person decides."
		if knows := in(found, "result", "capabilities", "extensions", ofEvents) != nil; knows != are || about != are {
			t.Errorf("there are some, %t: %v", are, found)
		}
		status, said := program.sends(t, message{method: "events/list"})
		if !are {
			if status != 404 || codeIn(said) != -32601 || codeIn(program.polls(t, object{})) != -32601 {
				t.Errorf("there are none: %d %v", status, said)
			}
			continue
		}
		described := isDecided()
		described["_meta"], described["delivery"] = object{method: list, limit: 3.0}, []any{"poll"}
		if !reflect.DeepEqual(in(said, "result", "events"), any([]any{described})) || in(said, "result", "resultType") != "complete" {
			t.Errorf("the list: %v", said)
		}
	}
}

// An agent reads the fields in the order in which whoever wrote the contract has put them.
func TestAnEventKeepsTheOrderOfItsFields(t *testing.T) {
	t.Parallel()
	const choice = `{"type":"object","properties":{"title":{"type":"string"},"author":{"type":"string"}},"additionalProperties":false}`
	const payload = `{"type":"object","properties":{"since":{"type":"string"},"by":{"type":"string"}}}`
	described := isDecided()
	described["inputSchema"], described["payloadSchema"] = json.RawMessage(choice), json.RawMessage(payload)
	program := begins(t, decides(described), []string{list}, always(object{"mark": "8"}))
	_, said := program.hears(t, message{method: "events/list"})
	for _, written := range []string{choice, payload} {
		if !strings.Contains(string(said), written) {
			t.Errorf("%s is not there as it was written: %s", written, said)
		}
	}
}

// Events are there since 2026-07-28, and only whoever speaks that asks with `server/discover`.
func TestAnOlderAgentIsToldOfNoEvents(t *testing.T) {
	t.Parallel()
	program := tells(t, always(object{"mark": "8"}))
	_, greeted := program.sends(t, message{version: older, method: "initialize", params: object{
		"protocolVersion": older, "capabilities": object{}, "clientInfo": object{"name": "older", "version": "1"},
	}})
	if can, _ := in(greeted, "result", "capabilities").(object); can["tools"] == nil || can["extensions"] != nil {
		t.Errorf("%v", greeted)
	}
	for _, method := range []string{"events/list", "events/poll"} {
		if _, said := program.sends(t, message{version: older, method: method, params: object{"name": decided}}); codeIn(said) != -32601 {
			t.Errorf("%s: %v", method, said)
		}
	}
	if calls := program.since(); len(calls) != 0 {
		t.Errorf("%v", calls)
	}
}

// Those in between go by the header, so it says what the message says, once and in either form.
func TestTheHeaderNamesTheEvent(t *testing.T) {
	t.Parallel()
	coded := func(name string) string { return "=?base64?" + base64.StdEncoding.EncodeToString([]byte(name)) + "?=" }
	const french = "ordre.décidé"
	program := tells(t, always(object{"mark": "8"}))
	for _, one := range []struct {
		names []string
		asked string
		code  float64
	}{
		{[]string{decided}, decided, 0},
		{[]string{coded(decided)}, decided, 0},
		{[]string{coded(french)}, french, -32023},
		{nil, decided, -32020},
		{[]string{"order.lost"}, decided, -32020},
		{[]string{coded("order.lost")}, decided, -32020},
		{[]string{decided, "order.lost"}, decided, -32020},
		{[]string{decided, decided}, decided, -32020},
		{[]string{"=?base64?!?="}, decided, -32020},
		{[]string{"=?base64?!?="}, "=?base64?!?=", -32020},
	} {
		status, said := program.sends(t, message{method: "events/poll", names: one.names, params: object{"name": one.asked}})
		if codeIn(said) != one.code || (status == 400) != (one.code == -32020) {
			t.Errorf("%v for %s: %d %v", one.names, one.asked, status, said)
		}
	}
	if calls := program.since(); len(calls) != 2 {
		t.Errorf("%v", calls)
	}
}

func TestAMethodOfMCPThatIsNotThereIsNotKnown(t *testing.T) {
	t.Parallel()
	program := tells(t, always(object{"mark": "8"}))
	for _, method := range []string{"events/forget", "orders/list", "tasks/get"} {
		if status, said := program.sends(t, message{method: method}); status != 404 || codeIn(said) != -32601 {
			t.Errorf("%s: %d %v", method, status, said)
		}
	}
}

// A method may be a tool and tell an event.
func TestWhatIsShownIsAskedForEachMethodOnce(t *testing.T) {
	t.Parallel()
	both := decides(isDecided())
	both["tools"] = []any{object{"name": "ListDecisions", "inputSchema": object{"type": "object"}, "_meta": object{method: list}}}
	agents, err := handler(both, []string{list}, always(object{}), &component{})
	if err != nil {
		t.Fatal(err)
	}
	var asked []string
	program := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		agents.ServeHTTP(writer, request.WithContext(connectmcp.WithVisible(request.Context(), func(_ context.Context, methods []string) ([]string, error) {
			asked = slices.Clone(methods)
			return methods, nil
		})))
	}))
	t.Cleanup(program.Close)
	_, found := (&component{address: program.URL}).sends(t, message{method: "server/discover"})
	if in(found, "result", "instructions") != "A person decides." || !slices.Equal(asked, []string{list}) {
		t.Errorf("asked for %q: %v", asked, found)
	}
}

func TestAMethodThatStreamsIsNothingForAnAgent(t *testing.T) {
	t.Parallel()
	const streams = "/library.v1.Streams/Watch"
	tool, event, work := binds(), isDecided(), binds()
	in(tool["tools"].([]any)[0], "_meta").(object)[method] = streams       //nolint:forcetypeassert // It is written so.
	in(work["tools"].([]any)[0], "_meta", goesOn).(object)["in"] = streams //nolint:forcetypeassert // It is written so.
	event["_meta"].(object)[method] = streams                              //nolint:forcetypeassert // It is written so.
	for why, described := range map[string]object{
		streams + " streams, and a tool of MCP does not":               tool,
		streams + " streams, and an event of MCP does not":             decides(event),
		"Bind goes on in " + streams + ", and there is no such method": work,
	} {
		if _, err := handler(described, []string{bind, look, streams}, always(object{}), &component{}); err == nil || err.Error() != why {
			t.Errorf("expected: %s\nsaid:     %v", why, err)
		}
	}
}

func TestADescriptionOfAnEventThatCannotBeCarriedOutIsRefused(t *testing.T) {
	t.Parallel()
	refused := func(change func(event object)) string {
		other := isDecided()
		other["name"] = "order.lost"
		change(other)
		_, err := handler(decides(isDecided(), other), []string{list}, always(object{}), &component{})
		if err == nil {
			return ""
		}
		return err.Error()
	}
	meta := func(event object) object { return event["_meta"].(object) } //nolint:forcetypeassert // It is written above.
	for why, change := range map[string]func(object){
		"": func(object) {},
		"order.lost does not say what it can be chosen by":     func(event object) { delete(event, "inputSchema") },
		"order.lost does not name its method":                  func(event object) { delete(meta(event), method) },
		"order.lost does not say how many come":                func(event object) { meta(event)[limit] = 0 },
		"one has no name":                                      func(event object) { delete(event, "name") },
		"cannot unmarshal":                                     func(event object) { event["name"] = 7 },
		"two methods would be one event of MCP: order.decided": func(event object) { event["name"] = decided },
	} {
		if said := refused(change); (said == "") != (why == "") || !strings.Contains(said, why) {
			t.Errorf("expected: %s\nsaid:     %s", why, said)
		}
	}
}
