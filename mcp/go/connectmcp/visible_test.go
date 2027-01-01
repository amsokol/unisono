package connectmcp_test

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"

	"connectrpc.com/connect/v2"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

const newest = "2026-07-28"

// asksMCP sends a message in the name of a person, as an agent of this version does, and gives the status of HTTP and
// what has come.
func asksMCP(t *testing.T, address, person, method, version string) (int, string) {
	t.Helper()
	params := `{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1"}}`
	if version == newest {
		params = `{"_meta":{"io.modelcontextprotocol/protocolVersion":"` + newest + `","io.modelcontextprotocol/clientCapabilities":{},
			"io.modelcontextprotocol/clientInfo":{"name":"agent","version":"1"}}}`
	}
	message := fmt.Sprintf(`{"jsonrpc":"2.0","id":1,"method":%q,"params":%s}`, method, params)
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(message))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "Authorization": person,
		"Mcp-Protocol-Version": version, "Mcp-Method": method,
	} {
		request.Header.Set(name, value)
	}
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = response.Body.Close() }()
	said, err := io.ReadAll(response.Body)
	if err != nil {
		t.Fatal(err)
	}
	return response.StatusCode, string(said)
}

func TestWhoeverStandsBeforeTheHandlerSaysWhatIsShown(t *testing.T) {
	t.Parallel()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, shelf{})
	booksv1.RegisterCopiesServiceHandler(server, shelf{})
	booksv1.RegisterOrdersServiceHandler(server, booksv1.UnimplementedOrdersServiceHandler{})
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0", description(t))
	if err != nil {
		t.Fatal(err)
	}
	const getBook, getOrder = "/library.books.v1.BooksService/GetBook", "/library.books.v1.OrdersService/GetOrder"
	const listReturned, listDecisions = "/library.books.v1.BooksService/ListReturnedBooks", "/library.books.v1.OrdersService/ListOrderDecisions"
	var mu sync.Mutex
	var asked [][]string
	// lists gives what was asked for since the last time.
	lists := func() [][]string {
		mu.Lock()
		defer mu.Unlock()
		since := asked
		asked = nil
		return since
	}
	program := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		person := request.Header.Get("Authorization")
		if person == "nobody says" {
			agents.ServeHTTP(writer, request)
			return
		}
		agents.ServeHTTP(writer, request.WithContext(connectmcp.WithVisible(request.Context(), func(_ context.Context, methods []string) ([]string, error) {
			mu.Lock()
			defer mu.Unlock()
			asked = append(asked, slices.Clone(methods))
			switch person {
			case "a reader":
				return []string{getBook, "/library.books.v1.CopiesService/TakeCopy", "/nobody/Nothing"}, nil
			case "an orderer":
				return []string{getOrder}, nil
			case "a listener":
				return []string{listDecisions}, nil
			case "a stranger":
				return nil, nil
			case "too early":
				return methods, connect.NewError(connect.CodeUnavailable, "Nobody can say it now.")
			default:
				return methods, nil
			}
		})))
	}))
	t.Cleanup(program.Close)
	const books = "The books of the library, and how many copies of each stand on the shelf."
	const orders = "The wishes for books that the library does not have yet."
	const everything = "FindBooks GetBook GetOrder OrderBook"
	for person, sees := range map[string]struct{ tools, events, about string }{
		"nobody says": {everything, "book.returned order.decided", books + "\n\n" + orders},
		"the head":    {everything, "book.returned order.decided", books + "\n\n" + orders},
		"a reader":    {"GetBook", "", books},
		"an orderer":  {"GetOrder", "", orders},
		"a listener":  {"", "order.decided", orders},
		"a stranger":  {"", "", ""},
	} {
		for version, methods := range map[string][]string{"2025-06-18": {"tools/list", "initialize"}, newest: {"tools/list", "events/list", "server/discover"}} {
			for _, method := range methods {
				status, said := asksMCP(t, program.URL, person, method, version)
				var answer struct {
					Result struct {
						Tools        *[]struct{ Name string }
						Events       *[]struct{ Name string }
						Instructions string
						CacheScope   string
						TTLMs        *int
					}
				}
				if err := json.Unmarshal([]byte(said), &answer); err != nil || status != http.StatusOK {
					t.Fatalf("%s, %s: %d %s", person, method, status, said)
				}
				expected := []string{"/library.books.v1.BooksService/FindBooks", getBook, listReturned, getOrder, listDecisions, "/library.books.v1.OrdersService/OrderBook"}
				if list, isList := map[string]*[]struct{ Name string }{
					"tools/list": answer.Result.Tools, "events/list": answer.Result.Events,
				}[method]; isList {
					var names []string
					if list == nil {
						t.Fatalf("%s: no list: %s", person, said)
					}
					for _, one := range *list {
						names = append(names, one.Name)
					}
					seen := sees.tools
					expected = slices.DeleteFunc(expected, func(name string) bool { return name == listReturned || name == listDecisions })
					if method == "events/list" {
						seen, expected = sees.events, []string{listReturned, listDecisions}
					}
					if got := strings.Join(names, " "); got != seen {
						t.Errorf("%s, %s: sees %q", person, method, got)
					}
				} else if got := answer.Result.Instructions; got != sees.about {
					t.Errorf("%s, %s: is told %q", person, method, got)
				}
				if version == newest && method != "events/list" && (answer.Result.CacheScope != "private" || answer.Result.TTLMs == nil || *answer.Result.TTLMs != 0) {
					t.Errorf("%s, %s: another person would get this from a cache: %s", person, method, said)
				}
				once := [][]string{expected}
				if person == "nobody says" {
					once = nil
				}
				lists := lists()
				for _, one := range lists {
					slices.Sort(one)
				}
				if !slices.EqualFunc(lists, once, slices.Equal) {
					t.Errorf("%s, %s: it was asked for %q", person, method, lists)
				}
			}
		}
	}
	for version, methods := range map[string][]string{"2025-06-18": {"tools/list", "initialize"}, newest: {"tools/list", "events/list", "server/discover"}} {
		for _, method := range methods {
			status, said := asksMCP(t, program.URL, "too early", method, version)
			if status != http.StatusServiceUnavailable || said != `{"code":"unavailable","message":"Nobody can say it now."}` {
				t.Errorf("%s: %d %s", method, status, said)
			}
		}
	}
	// Else whoever says it is asked for nothing, and an agent hears an error of a server that is well.
	nothing, err := connectmcp.NewHandler(connect.NewServer(), "library", "1.0.0", description(t))
	if err != nil {
		t.Fatal(err)
	}
	empty := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		nothing.ServeHTTP(writer, request.WithContext(connectmcp.WithVisible(request.Context(), func(context.Context, []string) ([]string, error) {
			return nil, connect.NewError(connect.CodeUnavailable, "Nobody can say it now.")
		})))
	}))
	t.Cleanup(empty.Close)
	for _, method := range []string{"tools/list", "server/discover"} {
		if status, said := asksMCP(t, empty.URL, "anybody", method, newest); status != http.StatusOK {
			t.Errorf("%s: %d %s", method, status, said)
		}
	}
	// What is hidden is there all the same.
	hidden := connect.NewClient(connectmcp.NewTransport(program.Client(), program.URL), as("nobody"))
	if _, err := booksv1.NewBooksServiceClient(hidden).GetBook(t.Context(), get(novel)); err != nil {
		t.Error(err)
	}
}

// shows is a server of the books in which this function says what is shown.
func shows(t *testing.T, visible func(context.Context, []string) ([]string, error)) string {
	t.Helper()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, shelf{})
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0", description(t))
	if err != nil {
		t.Fatal(err)
	}
	program := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		agents.ServeHTTP(writer, request.WithContext(connectmcp.WithVisible(request.Context(), visible)))
	}))
	t.Cleanup(program.Close)
	return program.URL
}

// The SDK asks in a goroutine of its own, where a panic would end the whole program.
func TestAMistakeInWhatSaysWhatIsShownEndsOnlyTheMessage(t *testing.T) {
	t.Parallel()
	address := shows(t, func(context.Context, []string) ([]string, error) { panic("private") })
	for method, version := range map[string]string{"tools/list": newest, "server/discover": newest, "initialize": "2025-06-18"} {
		if status, said := asksMCP(t, address, "anybody", method, version); status != http.StatusInternalServerError || said != `{"code":"internal"}` {
			t.Errorf("%s: %d %s", method, status, said)
		}
	}
}

// Up to 2025-03-26 several of them may come as one.
func TestMessagesThatComeTogetherGetOneError(t *testing.T) {
	t.Parallel()
	address := shows(t, func(context.Context, []string) ([]string, error) {
		return nil, connect.NewError(connect.CodeUnavailable, "Nobody can say it now.")
	})
	one := `{"jsonrpc":"2.0","id":%d,"method":"tools/list","params":{}}`
	message := fmt.Sprintf("["+one+","+one+","+one+"]", 1, 2, 3)
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(message))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "Mcp-Protocol-Version": "2025-03-26",
	} {
		request.Header.Set(name, value)
	}
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = response.Body.Close() }()
	if said, err := io.ReadAll(response.Body); err != nil || string(said) != `{"code":"unavailable","message":"Nobody can say it now."}` {
		t.Errorf("%d %s, %v", response.StatusCode, said, err)
	}
}

// Whoever believed it would never ask again, and miss that they may see more now.
func TestTheServerPromisesNoWordThatTheListHasChanged(t *testing.T) {
	t.Parallel()
	address := shows(t, func(_ context.Context, methods []string) ([]string, error) { return methods, nil })
	for version, expected := range map[string]string{
		newest: `{"extensions":{"io.modelcontextprotocol/events":{}},"tools":{}}`,
		// It knows nothing of events.
		"2025-06-18": `{"tools":{}}`,
	} {
		method := "server/discover"
		if version != newest {
			method = "initialize"
		}
		_, said := asksMCP(t, address, "anybody", method, version)
		var answer struct {
			Result struct{ Capabilities json.RawMessage }
		}
		if err := json.Unmarshal([]byte(said), &answer); err != nil || string(answer.Result.Capabilities) != expected {
			t.Errorf("%s: %s, %v", method, said, err)
		}
	}
}

// A mark for the next page would tell the name of one that is hidden.
func TestTheListComesAsAWholeHoweverLongItIs(t *testing.T) {
	t.Parallel()
	const many = 1002
	server, tools := connect.NewServer(), make([]string, 0, many)
	for at := range many {
		path := fmt.Sprintf("/library.v1.Many/Secret%04d", at)
		server.Register(connect.Method{Spec: connect.Spec{Procedure: path}, Handler: func(context.Context, connect.Spec, connect.ServerStream) error { return nil }})
		tools = append(tools, fmt.Sprintf(`{"name":"Secret%04d","inputSchema":{"type":"object"},"_meta":{"io.github.amsokol.unisono/method":%q}}`, at, path))
	}
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0", []byte(`{"tools":[`+strings.Join(tools, ",")+`]}`))
	if err != nil {
		t.Fatal(err)
	}
	program := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		agents.ServeHTTP(writer, request.WithContext(connectmcp.WithVisible(request.Context(), func(_ context.Context, methods []string) ([]string, error) {
			if len(methods) != many {
				t.Errorf("it is asked for %d of them", len(methods))
			}
			return []string{"/library.v1.Many/Secret1001"}, nil
		})))
	}))
	t.Cleanup(program.Close)
	_, said := asksMCP(t, program.URL, "anybody", "tools/list", newest)
	if strings.Count(said, `"name":"Secret`) != 1 || !strings.Contains(said, `"name":"Secret1001"`) || strings.Contains(said, "nextCursor") {
		t.Error(said)
	}
}
