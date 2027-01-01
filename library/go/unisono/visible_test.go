package unisono_test

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	eventv1 "github.com/amsokol/unisono/library/go/generated/unisono/event/v1"
	mcpv1 "github.com/amsokol/unisono/library/go/generated/unisono/mcp/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// What an agent gets to see of a program.

// shows is an extension that answers in its own way what of these methods is seen.
type shows struct {
	unisono.BaseExtension

	seen *seen
	name string
	says func(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error)
}

type enteredKey struct{}

func (s shows) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	return context.WithValue(ctx, enteredKey{}, "entered"), nil
}

func (s shows) VisibleInMCP(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
	names := make([]string, 0, len(methods))
	for _, method := range methods {
		names = append(names, method.Path[strings.LastIndex(method.Path, "/")+1:])
	}
	slices.Sort(names)
	s.seen.note(s.name + " " + ctx.Value(enteredKey{}).(string) + ": " + strings.Join(names, " "))
	return s.says(ctx, methods)
}

func ordered(server *connect.Server) {
	booksv1.RegisterOrdersServiceHandler(server, booksv1.UnimplementedOrdersServiceHandler{})
}

// asksMCP sends a message without parameters to the address of MCP.
func asksMCP(t *testing.T, address, method string, params string) string {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+"/mcp",
		strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"`+method+`","params":`+params+`}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Accept", "application/json, text/event-stream")
	request.Header.Set("Content-Type", "application/json")
	if strings.HasPrefix(method, "events/") {
		// Only the newest MCP has them.
		request.Header.Set("Mcp-Protocol-Version", "2026-07-28")
		request.Header.Set("Mcp-Method", method)
	}
	return answerTo(t, request)
}

const greeting = `{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1"}}`

const ofTheNewest = `{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},
	"io.modelcontextprotocol/clientInfo":{"name":"agent","version":"1"}}}`

// isSeen are the names of the tools and of the events, and the first words of what the program is about.
func isSeen(t *testing.T, address string) string {
	t.Helper()
	var list struct {
		Result struct {
			Tools, Events []struct{ Name string }
			Instructions  string
		}
	}
	var names []string
	for _, asks := range [][2]string{{"tools/list", "{}"}, {"events/list", ofTheNewest}, {"initialize", greeting}} {
		method, params := asks[0], asks[1]
		said := asksMCP(t, address, method, params)
		if err := json.Unmarshal([]byte(strings.TrimPrefix(said, "200 application/json ")), &list); err != nil {
			t.Fatalf("%s: %v", said, err)
		}
	}
	for _, one := range append(list.Result.Tools, list.Result.Events...) {
		names = append(names, one.Name)
	}
	for part := range strings.SplitSeq(list.Result.Instructions, "\n\n") {
		first, _, _ := strings.Cut(strings.TrimPrefix(part, "The "), " ")
		names = append(names, first)
	}
	return strings.Join(names, " ")
}

// decides tells of one order that has been decided.
type decides struct {
	booksv1.UnimplementedOrdersServiceHandler
}

func (decides) ListOrderDecisions(context.Context, *booksv1.ListOrderDecisionsRequest) (*booksv1.ListOrderDecisionsResponse, error) {
	order := booksv1.Order_builder{
		OrderId: proto.String("an-order"), Title: proto.String("A title"), State: booksv1.OrderState_ORDER_STATE_APPROVED.Enum(),
	}.Build()
	decision := booksv1.OrderDecision_builder{EventId: proto.String("a-decision"), HappenedAt: timestamppb.Now(), Order: order}.Build()
	return booksv1.ListOrderDecisionsResponse_builder{Events: []*booksv1.OrderDecision{decision}, Mark: proto.String("1")}.Build(), nil
}

// An event is for whoever calls the method, and for agents only when the contract says so.
func TestAnEventThatIsNotForAgents(t *testing.T) {
	t.Parallel()
	untold := changedIn("orders", func(file *descriptorpb.FileDescriptorProto) {
		for _, method := range file.Service[0].Method {
			if proto.HasExtension(method.Options, eventv1.E_Tells) {
				method.Options = proto.CloneOf(method.Options)
				proto.ClearExtension(method.Options, mcpv1.E_Event)
			}
		}
	})
	_, err := started([]unisono.Contract{untold}, all...)
	refused(t, err, "a contract cannot be read: its events are not the methods that it marks: /library.books.v1.OrdersService/ListOrderDecisions")

	var description map[string]any
	if err := json.Unmarshal([]byte(untold.Tools), &description); err != nil {
		t.Fatal(err)
	}
	description["events"] = slices.DeleteFunc(description["events"].([]any), func(event any) bool {
		return event.(map[string]any)["name"] == "order.decided"
	})
	written, err := json.Marshal(description)
	if err != nil {
		t.Fatal(err)
	}
	untold.Tools = string(written)
	program, err := started([]unisono.Contract{untold}, all...)
	if err != nil {
		t.Fatal(err)
	}
	there := component(t, program, logic{}.books, func(server *connect.Server) {
		booksv1.RegisterOrdersServiceHandler(server, decides{})
	})
	address := open(t, program, there)
	clients := everyProtocol(t, address)
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		heard, err := booksv1.NewOrdersServiceClient(client).ListOrderDecisions(t.Context(), &booksv1.ListOrderDecisionsRequest{})
		if err != nil || len(heard.GetEvents()) != 1 || heard.GetEvents()[0].GetEventId() != "a-decision" {
			t.Errorf("%s: a neighbour hears %v, %v", protocol, heard, err)
		}
	}
	if tools := asksMCP(t, address, "tools/list", "{}"); strings.Contains(tools, "ListOrderDecisions") || !strings.Contains(tools, "GetOrder") {
		t.Errorf("an agent has the tools %s", tools)
	}
	if events := asksMCP(t, address, "events/list", ofTheNewest); !strings.Contains(events, "book.returned") || strings.Contains(events, "order.decided") {
		t.Errorf("an agent hears of the events %s", events)
	}
}

func TestAnAgentSeesWhatNoExtensionLeavesOut(t *testing.T) {
	t.Parallel()
	const tools, events = "FindBooks GetBook GetOrder OrderBook", "ListOrderDecisions ListReturnedBooks"
	const everything = "FindBooks GetBook GetOrder ListOrderDecisions ListReturnedBooks OrderBook"
	// left gives back the methods with these names, and all at once whatever another one has left out.
	known := map[string]*unisono.Method{}
	left := func(names string) func(context.Context, []*unisono.Method) ([]*unisono.Method, error) {
		return func(_ context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
			for _, method := range methods {
				known[method.Path[strings.LastIndex(method.Path, "/")+1:]] = method
			}
			var found []*unisono.Method
			for name := range strings.FieldsSeq(names) {
				if known[name] != nil {
					found = append(found, known[name])
				}
			}
			// What it was given is its own.
			clear(methods)
			return found, nil
		}
	}
	for _, one := range []struct{ first, second, sees string }{
		{everything, everything, tools + " book.returned order.decided books wishes"},
		{"GetBook GetOrder OrderBook", everything, "GetBook GetOrder OrderBook books wishes"},
		{"GetBook GetOrder", "FindBooks GetBook", "GetBook books"},
		{"GetBook ListOrderDecisions", everything, "GetBook order.decided books wishes"},
		{"ListOrderDecisions", "ListOrderDecisions", "order.decided wishes"},
		{"GetOrder", "GetBook", " "},
		{"", everything, " "},
	} {
		clear(known)
		noted := &seen{}
		program := around(t, shows{seen: noted, name: "first", says: left(one.first)}, shows{seen: noted, name: "second", says: left(one.second)})
		address := open(t, program, component(t, program, logic{}.books, ordered))
		if sees := isSeen(t, address); strings.TrimSpace(sees) != strings.TrimSpace(one.sees) {
			t.Errorf("%q and then %q: an agent sees %q", one.first, one.second, sees)
		}
		// Once for each list, and once for what the program is about. The second hears of what the first has left.
		var steps []string
		for _, of := range []string{tools, events, everything} {
			given := slices.DeleteFunc(strings.Fields(of), func(name string) bool { return !slices.Contains(strings.Fields(one.first), name) })
			steps = append(steps, "first entered: "+of, "second entered: "+strings.Join(given, " "))
		}
		noted.expect(t, one.first, steps...)
		// A tool that is hidden is called as ever: whether it may be, is asked elsewhere.
		if said := asksMCP(t, address, "tools/call", `{"name":"FindBooks","arguments":{}}`); !strings.HasPrefix(said, "200 ") || strings.Contains(said, "no such tool") {
			t.Error(said)
		}
	}
}

// Else an agent would get the whole list, or one that is empty, for the time in which nobody can say it.
func TestAnAgentGetsNoListWhenNobodyCanSayWhatItSees(t *testing.T) {
	t.Parallel()
	type says = func(context.Context, []*unisono.Method) ([]*unisono.Method, error)
	for _, one := range []struct {
		says         says
		said, listen string
	}{
		{func(_ context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
			return methods, connect.NewError(connect.CodeUnavailable, "Nobody can say what you may see.")
		}, `503 application/json {"code":"unavailable","message":"Nobody can say what you may see."}`, "/mcp unavailable"},
		{func(_ context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
			return methods, connect.NewError(connect.CodeDataLoss, private).WithRemote()
		}, `500 application/json {"code":"internal","message":"Something that the method needs failed."}`, "/mcp internal"},
		{
			func(context.Context, []*unisono.Method) ([]*unisono.Method, error) { return nil, errors.New(private) },
			`500 application/json {"code":"unknown"}`, "/mcp unknown",
		},
		{
			func(context.Context, []*unisono.Method) ([]*unisono.Method, error) { panic(private) },
			`500 application/json {"code":"internal","message":"The call broke."}`, "/mcp internal",
		},
		{func(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
			<-ctx.Done()
			return methods, ctx.Err()
		}, `504 application/json {"code":"deadline_exceeded","message":"The call took too long."}`, "/mcp stopped deadline_exceeded"},
	} {
		noted := &seen{}
		program := around(t, follows{seen: noted}, shows{seen: &seen{}, says: one.says})
		address := open(t, program, component(t, program, logic{}.books))
		for method, params := range map[string]string{"tools/list": "{}", "initialize": greeting} {
			request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+"/mcp",
				strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"`+method+`","params":`+params+`}`))
			if err != nil {
				t.Fatal(err)
			}
			request.Header.Set("Accept", "application/json, text/event-stream")
			request.Header.Set("Content-Type", "application/json")
			request.Header.Set("Connect-Timeout-Ms", "500")
			begun := time.Now()
			if said := answerTo(t, request); said != one.said || time.Since(begun) > 10*time.Second {
				t.Errorf("%s: %s", method, said)
			}
			noted.expect(t, one.listen, one.listen)
		}
	}
	if said := logged.lines(t, map[string]string{"part": "unisono/problem", "method": "/mcp", "code": "data_loss"}); len(said) != 2 {
		t.Errorf("the log does not say why: %v", said)
	}
}

// Who may do what may be known to a neighbour, and it has to learn who asks, as with any other call.
func TestANeighbourIsAskedInTheNameOfWhoeverAsks(t *testing.T) {
	t.Parallel()
	program := around(t, names{})
	for way, neighbour := range everyWay(t, program, component(t, program, whose{}.component)) {
		reader := booksv1.NewBooksServiceClient(neighbour)
		var asked, limited atomic.Value
		showing := around(t, names{}, shows{seen: &seen{}, says: func(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
			answer, err := reader.GetBook(ctx, wanted("good"))
			asked.Store(answer.GetBook().GetTitle())
			until, has := ctx.Deadline()
			limited.Store(has && time.Until(until) <= 5*time.Second)
			// What the extension gives may be made anew.
			one := *methods[0]
			return []*unisono.Method{&one}, err
		}})
		address := open(t, showing, component(t, showing, logic{}.books))
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+"/mcp", strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}`))
		if err != nil {
			t.Fatal(err)
		}
		for name, value := range map[string]string{
			"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "Name": "ann", "Connect-Timeout-Ms": "5000",
		} {
			request.Header.Set(name, value)
		}
		if said := answerTo(t, request); strings.Count(said, `"inputSchema"`) != 1 {
			t.Errorf("%s: %s", way, said)
		}
		if asked.Load() != "ann>/mcp>"+getBook || limited.Load() != true {
			t.Errorf("%s: it was asked in the name of %v, and in the time of the message: %v", way, asked.Load(), limited.Load())
		}
	}
}

func TestNobodyIsAskedAnyLongerWhenTheAgentHangsUp(t *testing.T) {
	t.Parallel()
	asked, ended := make(chan struct{}), make(chan error)
	noted := &seen{}
	program := around(t, follows{seen: noted}, shows{seen: &seen{}, says: func(ctx context.Context, _ []*unisono.Method) ([]*unisono.Method, error) {
		asked <- struct{}{}
		<-ctx.Done()
		ended <- ctx.Err()
		return nil, ctx.Err()
	}})
	address := open(t, program, component(t, program, logic{}.books))
	for method, params := range map[string]string{"tools/list": "{}", "initialize": greeting} {
		ctx, leave := context.WithCancel(t.Context())
		request, err := http.NewRequestWithContext(ctx, http.MethodPost, address+"/mcp",
			strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"`+method+`","params":`+params+`}`))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Content-Type", "application/json")
		go func() { <-asked; leave() }()
		if response, err := http.DefaultClient.Do(request); err == nil {
			_ = response.Body.Close()
			t.Errorf("%s: it was answered", method)
		}
		select {
		case why := <-ended:
			if !errors.Is(why, context.Canceled) {
				t.Errorf("%s: %v", method, why)
			}
		case <-time.After(10 * time.Second):
			t.Fatalf("%s: it is still asked", method)
		}
		noted.expect(t, method, "/mcp stopped canceled")
	}
}
