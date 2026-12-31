package connectmcp_test

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

const (
	novel = "pride-and-prejudice"
	// The words of a library, which nobody outside may read.
	private = "somebody@example.test"
)

// What the method that waits tells: that it has begun, and that nobody waits for it any more.
var begun, hungUp = make(chan struct{}), make(chan struct{})

// A shelf has one book, and no copy of it.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler
}

func (shelf) TakeCopy(context.Context, *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	return nil, connect.NewError(connect.CodeFailedPrecondition, "All copies are lent.")
}

func (shelf) FindBooks(context.Context, *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	return &booksv1.FindBooksResponse{}, nil
}

func (shelf) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	switch request.GetId() {
	case "panic":
		panic(private)
	case "waits":
		begun <- struct{}{}
		<-ctx.Done()
		hungUp <- struct{}{}
		return nil, ctx.Err()
	case "long":
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(5 * time.Second):
			return nil, connect.NewError(connect.CodeDataLoss, "Nobody told the method to stop.")
		}
	case "known":
		info, _ := connect.CallInfoForServerContext(ctx)
		if _, limited := ctx.Deadline(); !limited || info.PeerAddr == "" {
			return nil, connect.Errorf(connect.CodeDataLoss, "limited %t, from %q", limited, info.PeerAddr)
		}
		fallthrough
	case novel:
		return booksv1.GetBookResponse_builder{Book: booksv1.Book_builder{
			Id:     proto.String(novel),
			Title:  proto.String("Pride and Prejudice"),
			Author: proto.String("Jane Austen"),
			Copies: proto.Int32(0),
			Genre:  booksv1.Genre_GENRE_NOVEL.Enum(),
		}.Build()}.Build(), nil
	case "remote":
		return nil, connect.NewError(connect.CodeNotFound, private).WithRemote()
	case "library":
		return nil, io.ErrUnexpectedEOF
	case "none":
		// It is no error, and Go takes it for one because it has a type.
		var none *connect.Error
		return nil, none
	case "none-of-others":
		var none *os.PathError
		return nil, none
	default:
		detail, err := connectproto.NewErrorDetail(&errdetails.ErrorInfo{Reason: "BOOK_NOT_FOUND"})
		if err != nil {
			return nil, err
		}
		return nil, connect.NewError(connect.CodeNotFound, "No such book.").WithDetail(detail)
	}
}

// signIn is an interceptor of Connect and knows nothing of the protocols.
func signIn(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		info, _ := connect.CallInfoForServerContext(ctx)
		if strings.HasSuffix(spec.Procedure, "/GetBook") && info.RequestHeader().Get("Authorization") != "Bearer anna" {
			info.ResponseHeader().Set("WWW-Authenticate", "Bearer")
			return connect.NewError(connect.CodeUnauthenticated, "Sign in.")
		}
		return next(ctx, spec, stream)
	}
}

func description(t *testing.T) []byte { return written(t, "books") }

func written(t *testing.T, contract string) []byte {
	t.Helper()
	text, err := os.ReadFile("../../../example/" + contract + "/api/generated/" + contract + ".mcp.json")
	if err != nil {
		t.Fatal(err)
	}
	return text
}

func library(t *testing.T) *httptest.Server {
	t.Helper()
	server := connect.NewServer(signIn)
	booksv1.RegisterBooksServiceHandler(server, shelf{})
	booksv1.RegisterCopiesServiceHandler(server, shelf{})
	mux := http.NewServeMux()
	connecthttp.Mount(mux, server)
	// It has no loans, and an agent hears nothing of them.
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0", written(t, "loans"), description(t))
	if err != nil {
		t.Fatal(err)
	}
	mux.Handle("/mcp", agents)
	program := httptest.NewServer(mux)
	t.Cleanup(program.Close)
	return program
}

func as(person string) connect.ClientInterceptor {
	return func(next connect.ClientFunc) connect.ClientFunc {
		return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
			info, _ := connect.CallInfoForClientContext(ctx)
			if person != "" {
				info.RequestHeader().Set("Authorization", "Bearer "+person)
			}
			return next(ctx, spec)
		}
	}
}

// Over HTTP a method that panics breaks the connection, and one of MCP carries more than one call.
var panicked = map[string]connect.Code{"connect": connect.CodeUnavailable, "mcp": connect.CodeInternal}

// Whatever holds over Connect holds over MCP.
func TestAMethodIsTheSameOverMCP(t *testing.T) {
	t.Parallel()
	program := library(t)
	for name, transport := range map[string]connect.Transport{
		"connect": connecthttp.NewTransport(program.Client(), program.URL),
		"mcp":     connectmcp.NewTransport(program.Client(), program.URL+"/mcp"),
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			stranger := booksv1.NewBooksServiceClient(connect.NewClient(transport))
			if _, err := stranger.FindBooks(t.Context(), &booksv1.FindBooksRequest{}); err != nil {
				t.Errorf("what is open to everybody: %v", err)
			}
			ctx, info := connect.NewClientContext(t.Context())
			_, err := stranger.GetBook(ctx, get(novel))
			if connect.CodeOf(err) != connect.CodeUnauthenticated || info.ResponseHeader().Get("WWW-Authenticate") != "Bearer" {
				t.Errorf("a stranger: %v, %q", err, info.ResponseHeader().Get("WWW-Authenticate"))
			}

			anna := booksv1.NewBooksServiceClient(connect.NewClient(transport, as("anna")))
			found, err := anna.GetBook(t.Context(), get(novel))
			if err != nil {
				t.Fatal(err)
			}
			if book := found.GetBook(); book.GetTitle() != "Pride and Prejudice" || !book.HasCopies() {
				t.Errorf("a zero is lost: %v", book)
			}
			for id, code := range map[string]connect.Code{
				"unknown": connect.CodeNotFound,
				"remote":  connect.CodeInternal,
				"library": connect.CodeUnknown,
				"panic":   panicked[name],
				"none":    connect.CodeUnknown,
				// Whoever looks for its cause panics.
				"none-of-others": panicked[name],
			} {
				_, err := anna.GetBook(t.Context(), get(id))
				if connect.CodeOf(err) != code || strings.Contains(err.Error(), private) {
					t.Errorf("%s: %v", id, err)
				}
				// It is the method that has failed, and not the way back from it.
				if said := asError(t, err).Message(); code == connect.CodeUnknown && said != "" {
					t.Errorf("%s: %q", id, said)
				}
			}
			hurried, cancel := context.WithTimeout(t.Context(), time.Minute)
			defer cancel()
			if _, err := anna.GetBook(hurried, get("known")); err != nil {
				t.Errorf("the method does not know of its caller: %v", err)
			}
			brief, stop := context.WithTimeout(t.Context(), 50*time.Millisecond)
			defer stop()
			if _, err := anna.GetBook(brief, get("long")); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
				t.Errorf("a call whose time is over: %v", err)
			}
			_, err = anna.GetBook(t.Context(), get("unknown"))
			if said := asError(t, err); said.Message() != "No such book." || len(said.Details()) != 1 {
				t.Errorf("the error is not whole: %v, %v", said, said.Details())
			} else if detail, err := connectproto.UnmarshalErrorDetail(said.Details()[0]); err != nil ||
				!proto.Equal(detail, &errdetails.ErrorInfo{Reason: "BOOK_NOT_FOUND"}) {
				t.Errorf("the detail: %v, %v", detail, err)
			}
		})
	}
}

// The method learns of it by its context, and decides itself where it stops.
func TestAMethodLearnsThatItsCallerHasHungUp(t *testing.T) { //nolint:paralleltest // One channel tells of one call.
	program := library(t)
	for name, transport := range map[string]connect.Transport{
		"connect": connecthttp.NewTransport(program.Client(), program.URL),
		"mcp":     connectmcp.NewTransport(program.Client(), program.URL+"/mcp"),
	} {
		anna := booksv1.NewBooksServiceClient(connect.NewClient(transport, as("anna")))
		ctx, hangUp := context.WithCancel(t.Context())
		ended := make(chan error)
		go func() {
			_, err := anna.GetBook(ctx, get("waits"))
			ended <- err
		}()
		<-begun
		hangUp()
		if err := <-ended; connect.CodeOf(err) != connect.CodeCanceled {
			t.Errorf("%s: %v", name, err)
		}
		select {
		case <-hungUp:
		case <-time.After(5 * time.Second):
			t.Fatalf("%s: nobody told the method", name)
		}
	}
}

// The client here is that of the SDK, as agents have it.
func TestAnAgentFindsTheMethods(t *testing.T) {
	t.Parallel()
	program := library(t)
	agent := mcp.NewClient(&mcp.Implementation{Name: "agent", Version: "1"}, nil)
	session, err := agent.Connect(t.Context(), &mcp.StreamableClientTransport{
		Endpoint: program.URL + "/mcp", DisableStandaloneSSE: true,
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = session.Close() }()
	about := "The books of the library, and how many copies of each stand on the shelf."
	if told := session.InitializeResult().Instructions; told != about {
		t.Errorf("what the server is about: %q", told)
	}
	list, err := session.ListTools(t.Context(), nil)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, tool := range list.Tools {
		names = append(names, tool.Name)
		if tool.Description == "" || !tool.Annotations.ReadOnlyHint {
			t.Errorf("%s: %q, %v", tool.Name, tool.Description, tool.Annotations)
		}
	}
	// The contract does not make a tool of TakeCopy.
	if got := strings.Join(names, " "); got != "FindBooks GetBook" {
		t.Errorf("the tools: %s", got)
	}
	if _, err := session.CallTool(t.Context(), &mcp.CallToolParams{Name: "TakeCopy"}); err == nil {
		t.Error("a tool that is not there was called")
	}
}

// A program calls every method, whatever an agent gets.
func TestAMethodThatIsNoToolIsCalledByAProgram(t *testing.T) {
	t.Parallel()
	program := library(t)
	transport := connectmcp.NewTransport(program.Client(), program.URL+"/mcp")
	copies := booksv1.NewCopiesServiceClient(connect.NewClient(transport))
	_, err := copies.TakeCopy(t.Context(), &booksv1.TakeCopyRequest{})
	if said := asError(t, err); said.Code() != connect.CodeFailedPrecondition || said.Message() != "All copies are lent." {
		t.Error(said)
	}
}

// An agent reads the text alone, so the name of the error stands there too.
func TestAnAgentIsToldTheNameOfAnError(t *testing.T) {
	t.Parallel()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, shelf{})
	agents, err := connectmcp.NewHandler(server, "library", "1", description(t))
	if err != nil {
		t.Fatal(err)
	}
	program := httptest.NewServer(agents)
	t.Cleanup(program.Close)
	agent := mcp.NewClient(&mcp.Implementation{Name: "agent", Version: "1"}, nil)
	session, err := agent.Connect(t.Context(), &mcp.StreamableClientTransport{
		Endpoint: program.URL, DisableStandaloneSSE: true,
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = session.Close() }()
	told := func(input map[string]any) string {
		answer, err := session.CallTool(t.Context(), &mcp.CallToolParams{Name: "GetBook", Arguments: input})
		if err != nil {
			t.Fatal(err)
		}
		text, _ := answer.Content[0].(*mcp.TextContent)
		return text.Text
	}
	for id, expected := range map[string]string{
		"unknown": "not_found (BOOK_NOT_FOUND): No such book.",
		"library": "unknown",
	} {
		if text := told(map[string]any{"id": id}); text != expected {
			t.Errorf("%s: %s", id, text)
		}
	}
	// The schema says that there are no other fields.
	if text := told(map[string]any{"id": "a", "number": "b"}); text != `invalid_argument: There is no field "number". There are: "id".` {
		t.Errorf("a field that is not there: %s", text)
	}
	if text := told(map[string]any{"id": 7}); !strings.HasPrefix(text, "invalid_argument: The input cannot be read: ") {
		t.Errorf("a field of another kind: %s", text)
	}
	if text := told(map[string]any{strings.Repeat("ä", 200_000): 1}); len(text) > 1000 {
		t.Errorf("a long name is told again with %d bytes", len(text))
	}
}

// Whoever calls says how long they wait, in the header of Connect.
func TestACallEndsWhenItsTimeIsOver(t *testing.T) {
	t.Parallel()
	program := library(t)
	message := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"long"}}}`
	for limit, expected := range map[string]string{"50": "deadline_exceeded", "soon": "invalid_argument"} {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, program.URL+"/mcp", strings.NewReader(message))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Authorization", "Bearer anna")
		request.Header.Set("Connect-Timeout-Ms", limit)
		request.Header.Set("Content-Type", "application/json")
		response, err := program.Client().Do(request)
		if err != nil {
			t.Fatal(err)
		}
		body, err := io.ReadAll(response.Body)
		_ = response.Body.Close()
		if err != nil || !strings.Contains(string(body), expected) {
			t.Errorf("%s: %s, %v", limit, body, err)
		}
	}
}

// A server that others have made answers in the form that it likes.
func TestAServerOfOthersIsCalled(t *testing.T) {
	t.Parallel()
	others := mcp.NewServer(&mcp.Implementation{Name: "others", Version: "1"}, nil)
	others.AddTool(&mcp.Tool{Name: "GetBook", InputSchema: json.RawMessage(`{"type":"object"}`)},
		func(context.Context, *mcp.CallToolRequest) (*mcp.CallToolResult, error) {
			return &mcp.CallToolResult{StructuredContent: json.RawMessage(`{"book":{"title":"Dracula"}}`)}, nil
		})
	events := func(status int, form, body string) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("Content-Type", form)
			w.WriteHeader(status)
			_, _ = io.WriteString(w, body)
			if form == "text/event-stream" {
				// The stream stays open after the answer.
				_ = http.NewResponseController(w).Flush()
				<-r.Context().Done()
			}
		})
	}
	for name, server := range map[string]struct {
		handler http.Handler
		code    connect.Code
		text    string
	}{
		"the SDK": {handler: mcp.NewStreamableHTTPHandler(
			func(*http.Request) *mcp.Server { return others }, &mcp.StreamableHTTPOptions{Stateless: true})},
		"events": {handler: events(http.StatusOK, "text/event-stream",
			": hello\r\n\r\ndata:\r\n\r\n"+
				"event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\r\n\r\n"+
				"data: {\"jsonrpc\":\"2.0\",\"id\":1,\r\n"+
				"data: \"result\":{\"structuredContent\":{\"book\":{\"title\":\"Dracula\"}}}}\r\n\r\n")},
		"it broke": {
			handler: events(http.StatusOK, "application/json", `{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"It broke."}}`),
			code:    connect.CodeInternal, text: "It broke.",
		},
		"it is too new": {
			handler: events(http.StatusBadRequest, "application/json", `{"jsonrpc":"2.0","id":1,"error":{"code":-32022,"message":"Too new."}}`),
			code:    connect.CodeUnimplemented, text: "Too new.",
		},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			program := httptest.NewServer(server.handler)
			t.Cleanup(program.Close)
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			defer cancel()
			books := booksv1.NewBooksServiceClient(connect.NewClient(connectmcp.NewTransport(program.Client(), program.URL)))
			found, err := books.GetBook(ctx, get(novel))
			switch {
			case server.code != 0:
				if said := asError(t, err); said.Code() != server.code || said.Message() != server.text {
					t.Errorf("%v", said)
				}
			case err != nil:
				t.Error(err)
			case found.GetBook().GetTitle() != "Dracula":
				t.Errorf("%v", found)
			}
		})
	}
}

// The logic of a server that gives it on would else send its words, and who is meant by them, to its own
// caller.
func TestAnErrorOfTheWayIsNoneOfTheServerThatCalls(t *testing.T) {
	t.Parallel()
	gone := httptest.NewServer(http.NotFoundHandler())
	gone.Close()
	says := func(body string) string {
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(w, body) }))
		t.Cleanup(server.Close)
		return server.URL
	}
	for what, address := range map[string]string{
		"nobody is there":     gone.URL,
		"no address":          "http://books test",
		"no answer of MCP":    says("hello"),
		"an empty answer":     says("{}"),
		"no JSON of the tool": says(`{"result":{}}`),
		"another message":     says(`{"result":{"structuredContent":{"book":3}}}`),
		"a huge answer":       says(strings.Repeat(" ", 17<<20)),
	} {
		books := booksv1.NewBooksServiceClient(connect.NewClient(connectmcp.NewTransport(http.DefaultClient, address)))
		if _, err := books.GetBook(t.Context(), get(novel)); !asError(t, err).IsRemote() {
			t.Errorf("%s: %v", what, err)
		}
	}
}

// What a client of MCP needs to begin to sign in stands in the answer of HTTP.
func TestARefusalIsOneOfHTTP(t *testing.T) {
	t.Parallel()
	program := library(t)
	ask := func(origin string) (int, http.Header) {
		message := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a"}}}`
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, program.URL+"/mcp", strings.NewReader(message))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Accept", "application/json, text/event-stream")
		request.Header.Set("Content-Type", "application/json")
		if origin != "" {
			request.Header.Set("Origin", origin)
		}
		response, err := program.Client().Do(request)
		if err != nil {
			t.Fatal(err)
		}
		_ = response.Body.Close()
		return response.StatusCode, response.Header
	}
	if status, header := ask(""); status != http.StatusUnauthorized || header.Get("WWW-Authenticate") != "Bearer" {
		t.Errorf("a stranger: %d, %v", status, header)
	}
	if status, _ := ask("https://a.test"); status != http.StatusForbidden {
		t.Errorf("a page of another site: %d", status)
	}
}

func TestADescriptionThatDoesNotFitIsRefused(t *testing.T) {
	t.Parallel()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, shelf{})
	for said, descriptions := range map[string][][]byte{
		"two methods would be one tool of MCP: FindBooks": {description(t), description(t)},
		"A does not name its method":                      {[]byte(`{"tools":[{"name":"A","inputSchema":{"type":"object"}}]}`)},
		"cannot be read":                                  {[]byte(`nothing`)},
		"input schema must have type":                     {[]byte(`{"tools":[{"name":"FindBooks","_meta":{"io.github.amsokol.unisono/method":"/library.books.v1.BooksService/FindBooks"}}]}`)},
	} {
		if _, err := connectmcp.NewHandler(server, "library", "1", descriptions...); err == nil || !strings.Contains(err.Error(), said) {
			t.Errorf("expected: %s\nsaid:     %v", said, err)
		}
	}
}

func get(id string) *booksv1.GetBookRequest {
	return booksv1.GetBookRequest_builder{Id: proto.String(id)}.Build()
}

func asError(t *testing.T, err error) *connect.Error {
	t.Helper()
	var said *connect.Error
	if !errors.As(err, &said) {
		t.Fatalf("no error of Connect: %v", err)
	}
	return said
}
