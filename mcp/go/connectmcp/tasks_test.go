package connectmcp_test

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
)

const (
	bind    = "/library.v1.Books/Bind"
	look    = "/library.v1.Books/GetBinding"
	ofTasks = "io.modelcontextprotocol/tasks"
	goesOn  = "io.github.amsokol.unisono/goes_on"
	method  = "io.github.amsokol.unisono/method"
)

// binds is what the generator writes of a book that is bound anew, which takes a while.
func binds() object {
	return object{"tools": []any{
		object{"name": "Bind", "inputSchema": object{"type": "object"}, "_meta": object{
			method: bind,
			goesOn: object{
				"in": look, "asks": "bindingId", "number": []any{"binding", "id"}, "state": []any{"binding", "state"},
				"while": object{"WAITS": "It lies there.", "DRIES": "The glue dries."},
			},
		}},
		object{"name": "GetBinding", "inputSchema": object{"type": "object"}, "_meta": object{method: look}},
	}}
}

func binding(state string) object { return object{"binding": object{"id": "7/b", "state": state}} }

// bindery begins with one answer, and tells how the work stands with another.
func bindery(t *testing.T, first object, then func(string, object) (object, error)) *component {
	t.Helper()
	return begins(t, binds(), []string{bind, look}, func(method string, input object) (object, error) {
		if method == bind {
			return first, nil
		}
		return then(method, input)
	})
}

func (c *component) binds(t *testing.T, extensions ...string) object {
	t.Helper()
	_, said := c.sends(t, message{
		method: "tools/call", names: []string{"Bind"}, extensions: extensions, params: object{"name": "Bind", "arguments": object{}},
	})
	begun, _ := said["result"].(object)
	return begun
}

func (c *component) asksFor(t *testing.T, method, task string) object {
	t.Helper()
	_, said := c.sends(t, message{method: method, names: []string{task}, extensions: []string{ofTasks}, params: object{"taskId": task}})
	return said
}

func TestTheMethodThatTellsIsAskedAsTheOtherWas(t *testing.T) {
	t.Parallel()
	program := bindery(t, binding("WAITS"), always(binding("DRIES")))
	before := time.Now().Truncate(time.Second)
	begun := program.binds(t, ofTasks)
	task, _ := begun["taskId"].(string)
	ttl, isSaid := begun["ttlMs"]
	if begun["resultType"] != "task" || begun["status"] != "working" || begun["statusMessage"] != "It lies there." ||
		!isSaid || ttl != nil || begun["pollIntervalMs"] != 2000.0 || begun["structuredContent"] != nil {
		t.Errorf("what has begun: %v", begun)
	}
	created, _ := begun["createdAt"].(string)
	if when, err := time.Parse("2006-01-02T15:04:05Z", created); err != nil || when.Before(before) || when.After(time.Now()) {
		t.Errorf("begun at %q", created)
	}
	if calls := program.since(); len(calls) != 1 {
		t.Errorf("to begin is one call: %v", calls)
	}
	waits, _ := program.asksFor(t, "tasks/get", task)["result"].(object)
	if in(waits, "_meta", "io.modelcontextprotocol/serverInfo", "name") != "library" {
		t.Errorf("who has answered: %v", waits)
	}
	if waits["resultType"] != "complete" || waits["taskId"] != task || waits["status"] != "working" ||
		waits["statusMessage"] != "The glue dries." || waits["createdAt"] != created || waits["result"] != nil {
		t.Errorf("while it goes on: %v", waits)
	}
	calls := program.since()
	if len(calls) != 1 || calls[0].method != look || !reflect.DeepEqual(calls[0].input, object{"bindingId": "7/b"}) {
		t.Fatalf("a question is one call: %v", calls)
	}
	isOfAnna(t, calls[0])
}

func TestAStateThatIsNotSaidToGoOnIsTheEnd(t *testing.T) {
	t.Parallel()
	program := bindery(t, binding("WAITS"), always(binding("TORN")))
	task, _ := program.binds(t, ofTasks)["taskId"].(string)
	ended := program.asksFor(t, "tasks/get", task)
	_, waits := in(ended, "result").(object)["statusMessage"]
	if in(ended, "result", "status") != "completed" || in(ended, "result", "result", "resultType") != "complete" ||
		!reflect.DeepEqual(in(ended, "result", "result", "structuredContent"), any(binding("TORN"))) || waits {
		t.Errorf("%v", ended)
	}
	content, _ := in(ended, "result", "result", "content").([]any)
	var told object
	text, _ := in(content[0], "text").(string)
	if err := json.Unmarshal([]byte(text), &told); err != nil || !reflect.DeepEqual(told, binding("TORN")) || in(content[0], "type") != "text" {
		t.Errorf("the text of it: %v", content)
	}
}

// Whoever cannot follow a task gets what the method says, and so does everybody when the work has ended already or its
// number is not told.
func TestAnAnswerIsATaskOnlyWhenSomebodyCanFollowIt(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		said       object
		extensions []string
	}{
		{binding("WAITS"), nil},
		{binding("WAITS"), []string{"io.modelcontextprotocol/ui"}},
		{binding("BOUND"), []string{ofTasks}},
		{object{"binding": object{"state": "WAITS"}}, []string{ofTasks}},
		{object{"binding": object{"id": "", "state": "WAITS"}}, []string{ofTasks}},
		{object{"binding": object{"id": 7.0, "state": "WAITS"}}, []string{ofTasks}},
		{object{}, []string{ofTasks}},
	} {
		begun := bindery(t, one.said, always(object{})).binds(t, one.extensions...)
		if !reflect.DeepEqual(begun["structuredContent"], any(one.said)) || begun["resultType"] != "complete" {
			t.Errorf("%v for %v: %v", one.said, one.extensions, begun)
		}
	}
	program := bindery(t, binding("WAITS"), always(object{}))
	for what, one := range map[string]message{
		"a program, which calls the method itself": {params: object{"name": "Bind", "arguments": object{}, "_meta": object{method: bind}}},
		"an older agent": {version: older, params: object{"name": "Bind", "arguments": object{}}},
	} {
		one.method, one.names, one.extensions = "tools/call", []string{"Bind"}, []string{ofTasks}
		if _, said := program.sends(t, one); !reflect.DeepEqual(in(said, "result", "structuredContent"), any(binding("WAITS"))) {
			t.Errorf("%s: %v", what, said)
		}
	}
	// What the method refuses is no work.
	refuses := begins(t, binds(), []string{bind, look}, fails(connect.NewError(connect.CodeNotFound, "There is no such book.")))
	if begun := refuses.binds(t, ofTasks); begun["isError"] != true {
		t.Errorf("an error: %v", begun)
	}
}

// An error says nothing of the work: it ends in a state. So either there is no such work for whoever asks, or the client
// asks again.
func TestAnErrorIsNotTheEndOfTheWork(t *testing.T) {
	t.Parallel()
	const unknown, askAgain = -32602, -32603
	for code, said := range map[connect.Code]float64{
		connect.CodeNotFound:           unknown,
		connect.CodePermissionDenied:   unknown,
		connect.CodeInvalidArgument:    unknown,
		connect.CodeUnavailable:        askAgain,
		connect.CodeDeadlineExceeded:   askAgain,
		connect.CodeInternal:           askAgain,
		connect.CodeUnknown:            askAgain,
		connect.CodeFailedPrecondition: askAgain,
	} {
		program := bindery(t, binding("WAITS"), fails(connect.NewError(code, "The shop is closed.")))
		task, _ := program.binds(t, ofTasks)["taskId"].(string)
		answer := program.asksFor(t, "tasks/get", task)
		if codeIn(answer) != said || in(answer, "error", "message") != code.String()+": The shop is closed." {
			t.Errorf("%v: %v", code, answer)
		}
	}
	// Whoever has to sign in is told so by HTTP, or an agent does not begin to.
	program := bindery(t, binding("WAITS"), fails(connect.NewError(connect.CodeUnauthenticated, "Sign in.")))
	task, _ := program.binds(t, ofTasks)["taskId"].(string)
	if status, said := program.sends(t, message{
		method: "tasks/get", names: []string{task}, extensions: []string{ofTasks}, params: object{"taskId": task},
	}); status != 401 || said["code"] != "unauthenticated" {
		t.Errorf("a stranger: %d %v", status, said)
	}
}

// The contract says that the state is always there. When it is not, nobody knows whether the work has ended, and least of
// all that it has.
func TestAnAnswerWithoutAStateIsNotTheEndOfTheWork(t *testing.T) {
	t.Parallel()
	for _, answer := range []object{
		{},
		{"binding": nil},
		{"binding": object{"id": "7/b"}},
		{"binding": object{"id": "7/b", "state": nil}},
		{"binding": object{"id": "7/b", "state": 7}},
	} {
		program := bindery(t, binding("WAITS"), always(answer))
		task, _ := program.binds(t, ofTasks)["taskId"].(string)
		said := program.asksFor(t, "tasks/get", task)
		if codeIn(said) != -32603 || in(said, "error", "message") != look+" has answered without binding.state." {
			t.Errorf("%v: %v", answer, said)
		}
	}
}

// Nobody can end the work or say something to it, but whoever asks for what is not there hears so.
func TestATaskIsNeitherChangedNorEnded(t *testing.T) {
	t.Parallel()
	program := bindery(t, binding("WAITS"), always(binding("DRIES")))
	task, _ := program.binds(t, ofTasks)["taskId"].(string)
	program.since()
	for _, method := range []string{"tasks/update", "tasks/cancel"} {
		said := program.asksFor(t, method, task)
		result, _ := said["result"].(object)
		delete(result, "_meta")
		if calls := program.since(); !reflect.DeepEqual(result, object{"resultType": "complete"}) || len(calls) != 1 || calls[0].method != look {
			t.Errorf("%s: %v, %v", method, said, calls)
		}
	}
	for _, method := range []string{"tasks/get", "tasks/update", "tasks/cancel"} {
		// Of the second no work goes on, and the last one has another number in the header.
		for _, wrong := range []string{"nothing", "GetBinding.1798646400.Nw", "Take.1798646400.Nw"} {
			if said := program.asksFor(t, method, wrong); codeIn(said) != -32602 || in(said, "error", "message") != "There is no such task." {
				t.Errorf("%s of %s: %v", method, wrong, said)
			}
		}
		for _, names := range [][]string{nil, {"Bind.1798646400.Nw"}, {task, task}} {
			status, said := program.sends(t, message{method: method, names: names, extensions: []string{ofTasks}, params: object{"taskId": task}})
			if codeIn(said) != -32020 || status != 400 {
				t.Errorf("%s with the header %v: %d %v", method, names, status, said)
			}
		}
		for _, params := range []object{{}, {"taskId": 7}, {"taskId": ""}, {"taskid": task}} {
			_, said := program.sends(t, message{method: method, names: []string{task}, extensions: []string{ofTasks}, params: params})
			if codeIn(said) != -32602 || !strings.Contains(in(said, "error", "message").(string), "taskId") {
				t.Errorf("%s of %v: %v", method, params, said)
			}
		}
	}
	if calls := program.since(); len(calls) != 0 {
		t.Errorf("a question that cannot be read goes to no method: %v", calls)
	}
	for _, version := range []string{newest, older} {
		if status := program.sendsNothing(t, "tasks/get", version); status/100 != 4 && (version == newest || status != 200) {
			t.Errorf("%s without params: %d", version, status)
		}
	}
}

// It has never got a task, so it cannot ask for one.
func TestAnAgentThatKnowsNoTasksIsToldSo(t *testing.T) {
	t.Parallel()
	program := bindery(t, binding("WAITS"), always(binding("BOUND")))
	task, _ := program.binds(t, ofTasks)["taskId"].(string)
	program.since()
	needs := object{"requiredCapabilities": object{"extensions": object{ofTasks: object{}}}}
	for version, extensions := range map[string][]string{newest: nil, older: {ofTasks}} {
		_, said := program.sends(t, message{
			version: version, method: "tasks/get", names: []string{task}, extensions: extensions, params: object{"taskId": task},
		})
		if codeIn(said) != -32021 || !reflect.DeepEqual(in(said, "error", "data"), any(needs)) {
			t.Errorf("%s: %v", version, said)
		}
	}
	if calls := program.since(); len(calls) != 0 {
		t.Errorf("no method is asked: %v", calls)
	}
}

// Only a server with such tools says that it knows tasks, and only to whoever speaks a version that has them.
func TestAnAgentLearnsWhetherThereAreTasks(t *testing.T) {
	t.Parallel()
	with, without := bindery(t, object{}, always(object{})), begins(t, binds(), []string{look}, always(object{}))
	for program, are := range map[*component]bool{with: true, without: false} {
		_, found := program.sends(t, message{method: "server/discover"})
		if knows := in(found, "result", "capabilities", "extensions", ofTasks) != nil; knows != are || in(found, "result", "capabilities", "tools") == nil {
			t.Errorf("there are some, %t: %v", are, found)
		}
		status, said := program.sends(t, message{method: "tasks/get", names: []string{"a"}, extensions: []string{ofTasks}, params: object{"taskId": "a"}})
		if expected := map[bool]float64{true: -32602, false: -32601}[are]; codeIn(said) != expected || !are && status != 404 {
			t.Errorf("there are some, %t: %d %v", are, status, said)
		}
	}
	_, greeted := with.sends(t, message{version: older, method: "initialize", params: object{
		"protocolVersion": older, "capabilities": object{}, "clientInfo": object{"name": "older", "version": "1"},
	}})
	if can, _ := in(greeted, "result", "capabilities").(object); can["tools"] == nil || can["extensions"] != nil {
		t.Errorf("an older one: %v", greeted)
	}
}

func TestADescriptionOfWorkThatCannotBeCarriedOutIsRefused(t *testing.T) {
	t.Parallel()
	refused := func(change func(how object), methods ...string) string {
		described := binds()
		tools, _ := described["tools"].([]any)
		change(in(tools[0], "_meta", goesOn).(object)) //nolint:forcetypeassert // It is written above.
		_, err := handler(described, methods, always(object{}), &component{})
		if err == nil {
			return ""
		}
		return err.Error()
	}
	same := func(object) {}
	if said := refused(same, bind, look); said != "" {
		t.Errorf("a good one: %s", said)
	}
	if said := refused(same, bind); said != "Bind goes on in /library.v1.Books/GetBinding, and there is no such method" {
		t.Errorf("no such method: %q", said)
	}
	for _, name := range []string{"in", "asks", "number", "state", "while"} {
		for what, change := range map[string]func(object){
			"it is not there": func(how object) { delete(how, name) },
			"it is a number":  func(how object) { how[name] = 7 },
		} {
			if said := refused(change, bind, look); !strings.Contains(said, "cannot be read: what Bind says of its work: ") {
				t.Errorf("%s, %s: %q", name, what, said)
			}
		}
	}
}
