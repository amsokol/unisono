package unisono_test

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/dynamicpb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
	"github.com/amsokol/unisono/library/go/unisono/contract"
)

// What stands around a call, whatever becomes of it.

// around makes a program with these extensions, and with those that take the options which are left.
func around(t *testing.T, extensions ...unisono.Extension) *unisono.Program {
	t.Helper()
	program, err := started(both, append(extensions, all...)...)
	if err != nil {
		t.Fatal(err)
	}
	return program
}

// seen is what extensions have noted.
type seen struct {
	mu    sync.Mutex
	steps []string
}

func (s *seen) note(step string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.steps = append(s.steps, step)
}

// all gives so many steps, and more when there are more. The answer may be there a moment before the last.
func (s *seen) all(t *testing.T, many int) []string {
	t.Helper()
	for range 500 {
		s.mu.Lock()
		enough := len(s.steps) >= many
		s.mu.Unlock()
		if enough {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	time.Sleep(20 * time.Millisecond)
	s.mu.Lock()
	defer s.mu.Unlock()
	steps := s.steps
	s.steps = nil
	return steps
}

func (s *seen) expect(t *testing.T, what string, expected ...string) {
	t.Helper()
	if steps := s.all(t, len(expected)); !slices.Equal(steps, expected) {
		t.Errorf("%s:\nexpected: %q\nseen:     %q", what, expected, steps)
	}
}

// follows notes how each call has ended, one that came and one that went out.
type follows struct {
	unisono.BaseExtension

	*seen
}

func (f follows) end(which string) func(unisono.End) {
	return func(how unisono.End) {
		switch {
		case how.Stopped:
			f.note(fmt.Sprintf("%s stopped %s", which, how.Err.Code()))
		case how.Err != nil:
			f.note(fmt.Sprintf("%s %s", which, how.Err.Code()))
		default:
			f.note(which + " ok")
		}
	}
}

func (f follows) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	if (call.Method == nil) == (call.Open == nil) || call.Header == nil || call.ResponseHeader == nil {
		f.note(fmt.Sprintf("not whole: %+v", call))
	}
	return ctx, f.end(call.Path)
}

func (f follows) FollowOut(ctx context.Context, call *unisono.Outgoing) (context.Context, func(unisono.End)) {
	where := "here"
	if call.Address != "" {
		where = "there"
	}
	return ctx, f.end(where + " " + call.Path)
}

// steps notes what an extension sees of a method.
type steps struct {
	unisono.BaseExtension

	name string
	*seen
}

func (s steps) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if call.Method != nil && call.Path == getBook {
		s.note(s.name + " head")
	}
	return ctx, nil
}

func (s steps) InterceptUnary(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	if call.Path != getBook {
		return next(ctx, request)
	}
	s.note(s.name + " in " + request.(*booksv1.GetBookRequest).GetId())
	answer, err := next(ctx, request)
	s.note(fmt.Sprintf("%s out %t", s.name, answer.(*booksv1.GetBookResponse).HasBook()))
	return answer, err
}

func (s steps) Refused(_ context.Context, call *unisono.Call, why error) {
	s.note(fmt.Sprintf("%s refused %s %s", s.name, call.Path, connect.CodeOf(why)))
}

// strangers refuses a call without a token, with an error of its own and a header that says more.
type strangers struct {
	unisono.BaseExtension
}

func (strangers) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if call.Header.Get("Authorization") == "" {
		call.ResponseHeader.Set("WWW-Authenticate", "Bearer")
		return ctx, contract.WithProblem(connect.NewError(connect.CodeUnauthenticated, "Sign in."), "", "NO_TOKEN")
	}
	return ctx, nil
}

func (strangers) Send(ctx context.Context, header *connect.Header) error {
	if info, answers := connect.CallInfoForServerContext(ctx); answers {
		header.Set("Authorization", info.RequestHeader().Get("Authorization"))
	}
	return nil
}

func as(name string) connect.ClientInterceptor {
	return func(next connect.ClientFunc) connect.ClientFunc {
		return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
			info, _ := connect.CallInfoForClientContext(ctx)
			info.RequestHeader().Set("Authorization", "Bearer "+name)
			return next(ctx, spec)
		}
	}
}

// through gives every protocol a header more.
func through(clients map[string]*connect.Client, add connect.ClientInterceptor) map[string]*connect.Client {
	changed := map[string]*connect.Client{}
	for protocol, client := range clients {
		changed[protocol] = connect.NewClient(transport{client}, add)
	}
	return changed
}

// transport lets a client stand behind another one.
type transport struct{ client *connect.Client }

func (t transport) NewClientStream(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
	return t.client.CallClientStream(ctx, spec)
}

// whole notes when it begins to follow a call and when it hears of its end.
type whole struct {
	unisono.BaseExtension

	name string
	*seen
}

func (w whole) Follow(ctx context.Context, _ *unisono.Call) (context.Context, func(unisono.End)) {
	w.note(w.name + " begins")
	return ctx, func(unisono.End) { w.note(w.name + " ends") }
}

func (w whole) FollowOut(ctx context.Context, _ *unisono.Outgoing) (context.Context, func(unisono.End)) {
	w.note(w.name + " begins out")
	return ctx, func(unisono.End) { w.note(w.name + " ends out") }
}

func TestTheFirstExtensionBeginsFirstAndHearsLast(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, whole{name: "outside", seen: noted}, whole{name: "inside", seen: noted})
	nearby := program.Nearby(component(t, program, logic{}.books))
	if _, err := booksv1.NewBooksServiceClient(nearby).GetBook(t.Context(), wanted("good")); err != nil {
		t.Error(err)
	}
	noted.expect(t, "a call", "outside begins out", "inside begins out", "outside begins", "inside begins",
		"inside ends", "outside ends", "inside ends out", "outside ends out")
}

type stepKey struct{}

// begin sends along what it has put into the context when it began to follow the call.
type begin struct {
	unisono.BaseExtension
}

func (begin) FollowOut(ctx context.Context, _ *unisono.Outgoing) (context.Context, func(unisono.End)) {
	return context.WithValue(ctx, stepKey{}, "a step"), nil
}

func (begin) Send(ctx context.Context, header *connect.Header) error {
	step, _ := ctx.Value(stepKey{}).(string)
	header.Set("Name", step)
	return nil
}

func TestWhatFollowsACallOutCanSendAlong(t *testing.T) {
	t.Parallel()
	program := around(t, begin{}, names{})
	nearby := program.Nearby(component(t, program, whose{}.component))
	answer, err := booksv1.NewBooksServiceClient(nearby).GetBook(t.Context(), wanted("good"))
	if title := answer.GetBook().GetTitle(); err != nil || title != ">"+getBook {
		t.Errorf("%q, %v", title, err)
	}
	// The one that stands further inside in the list sends last.
	program = around(t, names{}, begin{})
	nearby = program.Nearby(component(t, program, whose{}.component))
	answer, err = booksv1.NewBooksServiceClient(nearby).GetBook(t.Context(), wanted("good"))
	if title := answer.GetBook().GetTitle(); err != nil || title != "a step>"+getBook {
		t.Errorf("%q, %v", title, err)
	}
}

// hands gives itself a word at a neighbour, and notes where it has come.
type hands struct {
	unisono.BaseExtension

	*seen
}

type wordKey struct{}

func wordIn(ctx context.Context) string {
	word, _ := ctx.Value(wordKey{}).(string)
	return word
}

func (hands) FollowOut(ctx context.Context, call *unisono.Outgoing) (context.Context, func(unisono.End)) {
	call.HandOver(wordKey{}, wordIn(ctx)+"first")
	call.HandOver(wordKey{}, wordIn(ctx)+"word")
	return ctx, nil
}

func (h hands) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	// A message of MCP is no call of a method yet.
	if call.Method != nil {
		h.note("follows " + wordIn(ctx))
	}
	return ctx, nil
}

func (h hands) InterceptUnary(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	h.note("stands around " + wordIn(ctx))
	return next(ctx, request)
}

func TestAnExtensionHandsOverToItselfInThisProgramOnly(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, hands{seen: noted})
	books := component(t, program, logic{}.books)
	for way, client := range everyWay(t, program, books) {
		asking := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, asks{books: booksv1.NewBooksServiceClient(client)}.component)))
		// What whoever calls has in its context does not get there, and what is handed over goes one step at a time.
		if _, err := asking.GetBook(context.WithValue(t.Context(), wordKey{}, "a "), wanted("good")); err != nil {
			t.Fatal(err)
		}
		expected := []string{"follows a word", "stands around a word", "follows ", "stands around "}
		if way == "through memory" {
			expected[2], expected[3] = "follows a wordword", "stands around a wordword"
		}
		noted.expect(t, way, expected...)
	}
}

// knows has the methods of all contracts that the program knows.
type knows struct {
	unisono.BaseExtension

	all map[string]*unisono.Method
}

func (k knows) Check(method *unisono.Method) error {
	k.all[method.Path] = method
	return nil
}

func TestAnExtensionKnowsWhichMethodsAreHere(t *testing.T) {
	t.Parallel()
	known := knows{all: map[string]*unisono.Method{}}
	program := around(t, known)
	const takeCopy = "/library.books.v1.CopiesService/TakeCopy"
	if known.all[getBook].IsHere() || known.all[takeCopy].IsHere() {
		t.Error("a method is here before its component")
	}
	component(t, program, logic{}.books)
	copied := *known.all[getBook]
	if !copied.IsHere() || known.all[takeCopy].IsHere() {
		t.Errorf("GetBook is here: %t, and TakeCopy: %t", copied.IsHere(), known.all[takeCopy].IsHere())
	}
}

// comes notes by which protocol each call has come.
type comes struct {
	unisono.BaseExtension

	*seen
}

func (c comes) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	c.note(call.Path + " " + call.Protocol + call.Verb)
	return ctx, nil
}

func TestAnExtensionKnowsByWhichProtocolACallCame(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, comes{seen: noted})
	there := component(t, program, logic{}.books)
	clients := everyProtocol(t, open(t, program, there))
	clients["memory"] = program.Nearby(there)
	for protocol, client := range clients {
		if _, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good")); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
		expected, known := map[string][]string{
			"gRPC": {getBook + " grpc"}, "gRPC-Web": {getBook + " grpcweb"}, "MCP": {"/mcp mcpPOST", getBook + " mcp"}, "memory": {getBook + " "},
		}[protocol]
		if !known {
			expected = []string{getBook + " connect"}
		}
		noted.expect(t, protocol, expected...)
	}
	// connect-go refuses these by itself.
	address := open(t, program, there)
	for form, protocol := range map[string]string{
		"application/grpc+odd": "grpc", "application/grpc-web+odd": "grpcweb", "application/odd": "connect",
	} {
		post(t, address+getBook, form, "")
		noted.expect(t, form, getBook+" "+protocol)
	}
}

// chains notes in which chain a call is, and whether it has more time than its message leaves it.
type chains struct {
	unisono.BaseExtension

	*seen
}

func (c chains) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	trace, _ := unisono.TraceOf(ctx)
	c.note(trace.ID)
	if call.Method == nil {
		time.Sleep(200 * time.Millisecond)
	} else if until, limited := ctx.Deadline(); !limited || time.Until(until) > 2810*time.Millisecond {
		c.note("it has more time than its message")
	}
	return ctx, nil
}

// marks puts something into the context when it begins to follow a message to the address of MCP, and notes where it
// finds that again.
type marks struct {
	unisono.BaseExtension

	*seen
}

func (m marks) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	if call.Method == nil {
		ctx = context.WithValue(ctx, stepKey{}, "a message")
	}
	return ctx, nil
}

func (m marks) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	m.note(fmt.Sprintf("%s has %v", call.Path, ctx.Value(stepKey{})))
	return ctx, nil
}

// Else an extension would take what it has found out of the message for what it knows of the tool.
func TestAToolLearnsNothingOfItsMessage(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, unisono.LogCalls(), marks{seen: noted})
	there := everyProtocol(t, open(t, program, component(t, program, logic{}.books)))["MCP"]
	if _, err := booksv1.NewBooksServiceClient(there).GetBook(t.Context(), wanted("good")); err != nil {
		t.Error(err)
	}
	noted.expect(t, "a tool", "/mcp has a message", getBook+" has <nil>")
}

func TestAToolBelongsToItsMessage(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, unisono.LogCalls(), chains{seen: noted})
	slow := waits{begun: make(chan struct{}, 1)}
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, open(t, program, component(t, program, slow.component))+"/mcp",
		strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"good"}}}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Accept", "application/json, text/event-stream")
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Connect-Timeout-Ms", "3000")
	// Whoever waits a little longer than they have said hears that it took too long.
	if said := answerTo(t, request); !strings.HasPrefix(said, "200 ") || !strings.Contains(said, "deadline_exceeded: ") {
		t.Error(said)
	}
	if steps := noted.all(t, 2); len(steps) != 2 || len(steps[0]) != 32 || steps[0] != steps[1] {
		t.Errorf("%q", steps)
	}
}

// The first of the list stands outside, whichever way a call comes, and one that refuses ends the call there.
func TestExtensionsStandOneInsideOfTheOther(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, steps{name: "outside", seen: noted}, steps{name: "between", seen: noted}, strangers{}, steps{name: "inside", seen: noted})
	there := component(t, program, logic{}.books)
	clients := everyProtocol(t, open(t, program, there))
	passed := []string{
		"outside head", "between head", "inside head", "outside in good", "between in good", "inside in good",
		"inside out true", "between out true", "outside out true",
	}
	for protocol, client := range through(clients, as("anna")) {
		if _, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good")); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
		noted.expect(t, protocol, passed...)
	}
	for protocol, client := range clients {
		ctx, info := connect.NewClientContext(t.Context())
		_, err := booksv1.NewBooksServiceClient(client).GetBook(ctx, wanted("good"))
		if connect.CodeOf(err) != connect.CodeUnauthenticated || info.ResponseHeader().Get("WWW-Authenticate") != "Bearer" ||
			asError(t, err).Message() != "Sign in." || contract.ProblemOf(err, "", "NO_TOKEN") != "NO_TOKEN" {
			t.Errorf("%s: %v, %v", protocol, err, info.ResponseHeader())
		}
		// The address of MCP is no way around them.
		if protocol == "MCP" {
			noted.expect(t, protocol, "between refused /mcp unauthenticated", "outside refused /mcp unauthenticated")
			continue
		}
		noted.expect(t, protocol, "outside head", "between head",
			"between refused "+getBook+" unauthenticated", "outside refused "+getBook+" unauthenticated")
	}
	// A neighbour does not take the word of the program that somebody is signed in.
	for way, neighbour := range everyWay(t, program, there) {
		asking := around(t, strangers{})
		address := open(t, asking, component(t, asking, finds{books: booksv1.NewBooksServiceClient(neighbour)}.component))
		client := connect.NewClient(transport{everyProtocol(t, address)["Connect"]}, as("anna"))
		if _, err := booksv1.NewBooksServiceClient(client).FindBooks(t.Context(), &booksv1.FindBooksRequest{}); err != nil {
			t.Errorf("%s: %v", way, err)
		}
		noted.expect(t, way, passed...)
	}
}

// finds asks its neighbour for a book, whatever it is asked.
type finds struct {
	booksv1.UnimplementedBooksServiceHandler
	books booksv1.BooksServiceClient
}

func (f finds) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, f) }

func (f finds) FindBooks(ctx context.Context, _ *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	found, err := f.books.GetBook(ctx, wanted("good"))
	if err != nil {
		return nil, err
	}
	return booksv1.FindBooksResponse_builder{Books: []*booksv1.Book{found.GetBook()}}.Build(), nil
}

// waits works until its caller goes, and says when it has begun.
type waits struct {
	booksv1.UnimplementedBooksServiceHandler
	begun chan struct{}
}

func (w waits) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, w) }

func (w waits) GetBook(ctx context.Context, _ *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	w.begun <- struct{}{}
	<-ctx.Done()
	return nil, ctx.Err()
}

func ofMCP(protocol, how string) []string {
	if protocol != "MCP" {
		return nil
	}
	return []string{"/mcp " + how}
}

// Whoever looks for a call has to find it.
func TestACallIsFollowedToItsEndWhateverEndsIt(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted}, unisono.InputCheck())
	for protocol, client := range everyProtocol(t, open(t, program, component(t, program, logic{}.books))) {
		reader := booksv1.NewBooksServiceClient(client)
		for id, how := range map[string]string{
			"good": "ok", "": "invalid_argument", "of-nobody": "not_found", "panic": "internal", "own-time": "deadline_exceeded",
			"plain": "unknown", "no-title": "internal",
		} {
			_, err := reader.GetBook(t.Context(), wanted(id))
			if (err == nil) != (how == "ok") {
				t.Errorf("%s: %v", id, err)
			}
			// An error of a tool is a good answer of MCP.
			noted.expect(t, protocol+" "+id, append([]string{getBook + " " + how}, ofMCP(protocol, "ok")...)...)
		}
	}
	slow := waits{begun: make(chan struct{})}
	for protocol, client := range everyProtocol(t, open(t, program, component(t, program, slow.component))) {
		ctx, leave := context.WithCancel(t.Context())
		gone := make(chan struct{})
		go func() {
			defer close(gone)
			_, _ = booksv1.NewBooksServiceClient(client).GetBook(ctx, wanted("good"))
		}()
		<-slow.begun
		leave()
		<-gone
		expected := append([]string{getBook + " stopped canceled"}, ofMCP(protocol, "stopped canceled")...)
		found := noted.all(t, len(expected))
		// The two end in no order.
		slices.Sort(found)
		if !slices.Equal(found, expected) {
			t.Errorf("%s: %q", protocol, found)
		}
	}
}

// connect-go refuses these by itself, or nobody does.
func TestACallIsFollowedThatNeverCameToItsMethod(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	address := open(t, program, component(t, program, logic{}.books))
	for _, one := range []struct{ form, body, how string }{
		{"application/json", "[", "invalid_argument"},
		{"application/proto", "\xff", "invalid_argument"},
		// Five bytes say how long a message of gRPC is, and this one is nothing of proto.
		{"application/grpc-web+proto", "\x00\x00\x00\x00\x01\xff", "invalid_argument"},
		{"text/plain", "", "invalid_argument"},
	} {
		post(t, address+getBook, one.form, one.body)
		noted.expect(t, one.form, getBook+" "+one.how)
	}
	send := func(verb, path string, headers map[string]string, body string) string {
		request, err := http.NewRequestWithContext(t.Context(), verb, address+path, strings.NewReader(body))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/json")
		request.Header.Set("Accept", "application/json, text/event-stream")
		for name, value := range headers {
			request.Header.Set(name, value)
		}
		return answerTo(t, request)
	}
	const list = `{"jsonrpc":"2.0","id":1,"method":"tools/list"}`
	for _, one := range []struct {
		what, verb, path string
		headers          map[string]string
		body, status, as string
	}{
		{"a form of packing", http.MethodPost, getBook, map[string]string{"Content-Encoding": "zstd"}, "{}", "501 ", getBook + " unimplemented"},
		{"over gRPC", http.MethodPost, getBook, map[string]string{"Content-Type": "application/grpc", "Grpc-Encoding": "zstd"}, "", "200 ", getBook + " unimplemented"},
		{"over gRPC-Web", http.MethodPost, getBook, map[string]string{"Content-Type": "application/grpc-web", "Grpc-Timeout": "soon"}, "", "200 ", getBook + " invalid_argument"},
		{"no time", http.MethodPost, getBook, map[string]string{"Connect-Timeout-Ms": "0"}, "{}", "504 ", getBook + " deadline_exceeded"},
		{"a time that is none", http.MethodPost, getBook, map[string]string{"Connect-Timeout-Ms": "soon"}, "{}", "400 ", getBook + " invalid_argument"},
		{"no time for an agent", http.MethodPost, "/mcp", map[string]string{"Connect-Timeout-Ms": "0"}, list, "504 ", "/mcp stopped deadline_exceeded"},
		{"the tools", http.MethodPost, "/mcp", nil, list, "200 ", "/mcp ok"},
		{"no message", http.MethodPost, "/mcp", nil, "[", "400 ", "/mcp invalid_argument"},
		// An agent asks whether the program says something by itself.
		{"a stream", http.MethodGet, "/mcp", nil, "", "405 ", "/mcp ok"},
		{"a page of another site", http.MethodPost, "/mcp", map[string]string{"Origin": "http://elsewhere.test"}, list, "403 ", "/mcp permission_denied"},
	} {
		if said := send(one.verb, one.path, one.headers, one.body); !strings.HasPrefix(said, one.status) {
			t.Errorf("%s: %s", one.what, said)
		}
		noted.expect(t, one.what, one.as)
	}
	for _, one := range []struct{ path, form string }{
		{getBook, "application/json"}, {getBook, "application/proto"}, {getBook, "application/grpc"}, {getBook, "application/grpc-web+proto"}, {"/mcp", "application/json"},
	} {
		breakOff(t, address, one.path, one.form)
		noted.expect(t, "broken off: "+one.path+" "+one.form, one.path+" stopped canceled")
	}
}

// breakOff sends the first byte of a call and hangs up.
func breakOff(t *testing.T, address, path, form string) {
	t.Helper()
	connection, err := (&net.Dialer{}).DialContext(t.Context(), "tcp", strings.TrimPrefix(address, "http://"))
	if err != nil {
		t.Fatal(err)
	}
	_, err = fmt.Fprintf(connection, "POST %s HTTP/1.1\r\nHost: library.test\r\nContent-Type: %s\r\n"+
		"Accept: application/json, text/event-stream\r\nContent-Length: 100\r\n\r\n{", path, form)
	time.Sleep(50 * time.Millisecond)
	if err := errors.Join(err, connection.Close()); err != nil {
		t.Fatal(err)
	}
}

// The application may let nobody send more than so much. That is refused and not broken off.
func TestACallIsFollowedThatIsTooLargeForTheApplication(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	routes, err := program.Open(component(t, program, logic{}.books))
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(http.MaxBytesHandler(routes, 100))
	defer server.Close()
	post(t, server.URL+getBook, "application/json", `{"id":"`+strings.Repeat("a", 100)+`"}`)
	noted.expect(t, "a large one", getBook+" resource_exhausted")
}

// reads notes the name of every error and what it says, whoever has given it.
type reads struct {
	unisono.BaseExtension

	*seen
}

func (r reads) end(which string) func(unisono.End) {
	return func(how unisono.End) {
		if how.Err == nil {
			r.note(which + "no error")
			return
		}
		r.note(which + unisono.ProblemName(how.Err) + ": " + how.Err.Message())
	}
}

func (r reads) Follow(ctx context.Context, _ *unisono.Call) (context.Context, func(unisono.End)) {
	return ctx, r.end("")
}

func (r reads) FollowOut(ctx context.Context, _ *unisono.Outgoing) (context.Context, func(unisono.End)) {
	return ctx, r.end("out ")
}

func TestAnExtensionReadsTheNameOfAnyError(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, reads{seen: noted}, strangers{})
	there := component(t, program, logic{}.books)
	clients := everyProtocol(t, open(t, program, there))
	// It is the error of the extension itself, and not what the protocol has made of it.
	const stranger = "NO_TOKEN: Sign in."
	for protocol, client := range clients {
		_, _ = booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
		noted.expect(t, protocol, stranger)
	}
	for protocol, client := range through(clients, as("anna")) {
		_, _ = booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("of-nobody"))
		expected := []string{"BOOK_NOT_FOUND: Gone."}
		if protocol == "MCP" {
			expected = append(expected, "no error")
		}
		noted.expect(t, protocol, expected...)
		_, _ = booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("no-name"))
		expected[0] = ": Not today."
		noted.expect(t, protocol, expected...)
	}
	for way, neighbour := range everyWay(t, program, there) {
		_, err := booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("good"))
		if name := unisono.ProblemName(err); name != "NO_TOKEN" {
			t.Errorf("%s: %q, %v", way, name, err)
		}
		noted.expect(t, way, stranger, "out "+stranger)
	}
}

// dawdles lets nobody in before they wait no longer.
type dawdles struct {
	unisono.BaseExtension
}

func (dawdles) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	<-ctx.Done()
	return ctx, ctx.Err()
}

func isCanceled(step string) bool { return strings.HasSuffix(step, " stopped canceled") }

func TestACallIsFollowedWhoseCallerWaitsNoLonger(t *testing.T) {
	t.Parallel()
	const late = "stopped deadline_exceeded"
	slow := waits{begun: make(chan struct{}, 100)}
	var all sync.WaitGroup
	defer func() {
		all.Wait()
		// That a call is over is no mistake of the extension that says so.
		if said := logged.lines(t, map[string]string{"part": "unisono/problem", "types": "context.deadlineExceededError"}); len(said) > 0 {
			t.Errorf("%v", said)
		}
	}()
	for protocol := range everyProtocol(t, "http://127.0.0.1:1") {
		before, atWork := []string{getBook + " " + late}, []string{getBook + " " + late}
		if protocol == "MCP" {
			before = ofMCP(protocol, late)
		}
		for what, one := range map[string]struct {
			extensions []unisono.Extension
			expected   []string
		}{"before the work": {[]unisono.Extension{dawdles{}}, before}, "at work": {nil, atWork}} {
			noted := &seen{}
			program := around(t, append([]unisono.Extension{follows{seen: noted}}, one.extensions...)...)
			client := everyProtocol(t, open(t, program, component(t, program, slow.component)))[protocol]
			calls := func() []string {
				// Whoever calls counts from a little earlier than the program, so with less time it is anybody's guess
				// whether they have waited to the end.
				hurried, end := context.WithTimeout(t.Context(), time.Second)
				defer end()
				_, err := booksv1.NewBooksServiceClient(client).GetBook(hurried, wanted("good"))
				if connect.CodeOf(err) != connect.CodeDeadlineExceeded {
					t.Errorf("%s, %s: %v", what, protocol, err)
				}
				found := noted.all(t, len(one.expected))
				if what == "at work" && protocol == "MCP" {
					// The tool may say so just before whoever calls has gone.
					found = slices.DeleteFunc(found, func(step string) bool { return step == "/mcp ok" || step == "/mcp "+late })
				}
				return found
			}
			all.Go(func() {
				found := calls()
				// On a busy machine the call may have been on its way for longer than the program makes allowance for.
				for tries := 1; tries < 5 && slices.ContainsFunc(found, isCanceled); tries++ {
					found = calls()
				}
				if !slices.Equal(found, one.expected) {
					t.Errorf("%s, %s: %q", what, protocol, found)
				}
			})
		}
	}
}

// breaks is an extension with a mistake in one of its steps.
type breaks struct {
	unisono.BaseExtension

	in string
}

func (b breaks) at(step string) {
	if b.in == step {
		panic(private)
	}
}

func (b breaks) Follow(ctx context.Context, _ *unisono.Call) (context.Context, func(unisono.End)) {
	b.at("Follow")
	return ctx, func(unisono.End) { b.at("its end") }
}

func (b breaks) InterceptHead(ctx context.Context, _ *unisono.Call) (context.Context, error) {
	b.at("InterceptHead")
	if b.in == "nothing" {
		var none *connect.Error
		return ctx, none
	}
	return ctx, nil
}

func (b breaks) InterceptUnary(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	b.at("InterceptUnary")
	switch answer, err := next(ctx, request); b.in {
	case "no answer":
		return nil, nil
	case "an empty one":
		return (*booksv1.GetBookResponse)(nil), nil
	case "that of another method":
		return &booksv1.FindBooksResponse{}, nil
	default:
		return answer, err
	}
}

func (b breaks) Send(context.Context, *connect.Header) error {
	b.at("Send")
	return nil
}

// That is a mistake of the program and not of whoever calls, and it ends the one call.
func TestACallIsFollowedInWhichAnExtensionBreaks(t *testing.T) {
	t.Parallel()
	for step, how := range map[string]string{
		"Follow": "internal", "its end": "ok", "InterceptHead": "internal", "InterceptUnary": "internal", "nothing": "unknown",
		"no answer": "internal", "an empty one": "internal", "that of another method": "internal",
	} {
		noted := &seen{}
		program := around(t, follows{seen: noted}, breaks{in: step})
		address := open(t, program, component(t, program, logic{}.books))
		for protocol, client := range everyProtocol(t, address) {
			_, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
			if (err == nil) != (how == "ok") || err != nil && connect.CodeOf(err).String() != how {
				t.Errorf("%s, %s: %v", step, protocol, err)
			}
			if err != nil && strings.Contains(err.Error(), private) {
				t.Errorf("%s, %s: it says what nobody may read: %v", step, protocol, err)
			}
			expected := append([]string{getBook + " " + how}, ofMCP(protocol, "ok")...)
			// The first call that comes over MCP is that of its address, and it ends there.
			if protocol == "MCP" && (step == "Follow" || step == "InterceptHead" || step == "nothing") {
				expected = ofMCP(protocol, how)
			}
			noted.expect(t, step+", "+protocol, expected...)
		}
	}
	isTold := func(line map[string]string) bool { return strings.Contains(line["place"], "extension_test.go:") }
	if !slices.ContainsFunc(logged.lines(t, map[string]string{"part": "unisono/panic", "method": getBook}), isTold) {
		t.Error("the log does not say where an extension has broken")
	}
	noted := &seen{}
	program := around(t, follows{seen: noted}, breaks{in: "Send"})
	there := program.Nearby(component(t, program, logic{}.books))
	if _, err := booksv1.NewBooksServiceClient(there).GetBook(t.Context(), wanted("good")); connect.CodeOf(err) != connect.CodeInternal ||
		!asError(t, err).IsRemote() {
		t.Error(err)
	}
	noted.expect(t, "Send", "here "+getBook+" internal")
}

// The one who asks follows its call out, and the neighbour the call that comes.
func TestACallToANeighbourIsFollowedOnBothSides(t *testing.T) {
	t.Parallel()
	here, there := &seen{}, &seen{}
	neighbour := around(t, follows{seen: there})
	address := open(t, neighbour, component(t, neighbour, logic{}.books))
	program := around(t, follows{seen: here})
	connected, err := program.At(address)
	overMCP, wrong := program.At(address, unisono.OverMCP("/mcp"))
	if err := errors.Join(err, wrong); err != nil {
		t.Fatal(err)
	}
	for way, client := range map[string]*connect.Client{
		"here": program.Nearby(component(t, program, logic{}.books)), "there": connected, "over MCP": overMCP,
	} {
		asking := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, asks{books: booksv1.NewBooksServiceClient(client)}.component)))
		for id, how := range map[string]string{"good": "ok", "named-nowhere": "not_found", "named-panic": "internal"} {
			_, _ = asking.GetBook(t.Context(), wanted(id))
			last := []string{way + " " + getBook + " " + how, getBook + " " + how, "here " + getBook + " " + how}
			if way == "here" {
				here.expect(t, way+" "+id, append([]string{getBook + " " + how}, last...)...)
				continue
			}
			last[0] = "there " + getBook + " " + how
			here.expect(t, way+" "+id, last...)
			expected := []string{getBook + " " + how}
			if way == "over MCP" {
				expected = append(expected, "/mcp ok")
			}
			there.expect(t, way+" "+id, expected...)
		}
	}
}

// What no protocol would carry does not go out, and whoever follows the call hears why.
func TestACallIsFollowedThatCannotBeSent(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	for way, neighbour := range everyWay(t, program, component(t, program, logic{}.books)) {
		_, err := booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("\xff"))
		where := "there"
		if way == "through memory" {
			where = "here"
		}
		if steps := noted.all(t, 1); err == nil || steps[len(steps)-1] != where+" "+getBook+" "+connect.CodeOf(err).String() {
			t.Errorf("%s: %q, %v", way, steps, err)
		}
		// One that whoever began it gives up, without a word.
		stream, err := neighbour.CallClientStream(t.Context(), connect.Spec{Procedure: getBook})
		if err != nil {
			t.Fatal(err)
		}
		_ = stream.Close()
		if steps := noted.all(t, 1); len(steps) == 0 || steps[len(steps)-1] != where+" "+getBook+" canceled" {
			t.Errorf("%s: %q", way, steps)
		}
	}
}

// What stands between two programs answers in its own way, breaks off, or not at all.
func TestACallIsFollowedWhoseNeighbourDoesNotAnswerAsOne(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted})
	for answer, how := range map[string]string{
		"401 Unauthorized\r\ncontent-length: 1":          "unauthenticated",
		"403 Forbidden\r\ncontent-length: 1":             "permission_denied",
		"404 Not Found\r\ncontent-length: 1":             "unimplemented",
		"502 Bad Gateway\r\ncontent-length: 1":           "unavailable",
		"500 Internal Server Error\r\ncontent-length: 1": "unknown",
		"": "stopped deadline_exceeded",
	} {
		listener, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = listener.Close() })
		go func() {
			connection, err := listener.Accept()
			if err != nil {
				return
			}
			// Go would close one that nobody holds any more.
			t.Cleanup(func() { _ = connection.Close() })
			_, _ = http.ReadRequest(bufio.NewReader(connection))
			if answer != "" {
				_, _ = fmt.Fprintf(connection, "HTTP/1.1 %s\r\n\r\n<", answer)
			}
		}()
		there, err := program.At("http://" + listener.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		// Only the neighbour that says nothing needs a caller who does not wait for long.
		waits := time.Minute
		if answer == "" {
			waits = 300 * time.Millisecond
		}
		ctx, end := context.WithTimeout(t.Context(), waits)
		_, err = booksv1.NewBooksServiceClient(there).GetBook(ctx, wanted("good"))
		end()
		if err == nil {
			t.Errorf("%s: no error", answer)
		}
		noted.expect(t, answer, "there "+getBook+" "+how)
	}
}

type nameKey struct{}

// names sends along the name that it finds in the context, and tells the logic of the one that has come.
type names struct {
	unisono.BaseExtension
}

func (names) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	return context.WithValue(ctx, nameKey{}, call.Header.Get("Name")+">"+call.Path), nil
}

func (names) Send(ctx context.Context, header *connect.Header) error {
	name, _ := ctx.Value(nameKey{}).(string)
	if name == "nobody" {
		return contract.WithProblem(connect.NewError(connect.CodeUnavailable, private), "", "NO_NAME")
	}
	header.Set("Name", name)
	return nil
}

// whose tells in the title of a book which name has come, and asks a neighbour as another one.
type whose struct {
	booksv1.UnimplementedBooksServiceHandler
	books booksv1.BooksServiceClient
}

func (w whose) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, w) }

func (w whose) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	if w.books == nil {
		title, _ := ctx.Value(nameKey{}).(string)
		answer, err := logic{}.GetBook(ctx, wanted("good"))
		answer.GetBook().SetTitle(title)
		return answer, err
	}
	if request.GetId() != "the-same" {
		ctx = context.WithValue(ctx, nameKey{}, request.GetId())
	}
	return w.books.GetBook(ctx, wanted("good"))
}

// It takes what the extensions have found out, and what the code has put there for a piece of its work.
func TestACallThatGoesOutTakesAlongWhatTheContextKnows(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, follows{seen: noted}, names{})
	for way, neighbour := range everyWay(t, program, component(t, program, whose{}.component)) {
		asking := component(t, program, whose{books: booksv1.NewBooksServiceClient(neighbour)}.component)
		address := open(t, program, asking)
		for protocol, client := range everyProtocol(t, address) {
			reader := booksv1.NewBooksServiceClient(client)
			for id, name := range map[string]string{
				// Over MCP it is the name that came to the tool, and not that at the address of MCP.
				"the-same": ">" + getBook + ">" + getBook, "the-night": "the-night>" + getBook,
			} {
				if answer, err := reader.GetBook(t.Context(), wanted(id)); err != nil || answer.GetBook().GetTitle() != name {
					t.Errorf("%s, %s: %q, %v", way, protocol, answer.GetBook().GetTitle(), err)
				}
			}
			noted.all(t, 1)
			_, err := reader.GetBook(t.Context(), wanted("nobody"))
			if connect.CodeOf(err) != connect.CodeUnavailable || strings.Contains(err.Error(), private) {
				t.Errorf("%s, %s: %v", way, protocol, err)
			}
			if steps := noted.all(t, 2); !strings.HasSuffix(steps[0], getBook+" unavailable") || !strings.HasPrefix(steps[0], "here") && !strings.HasPrefix(steps[0], "there") {
				t.Errorf("%s, %s: %q", way, protocol, steps)
			}
		}
	}
}

// begins opens a transaction before the work, and puts another answer in the place of the one that it gets.
type begins struct {
	unisono.BaseExtension

	*seen
}

func (b begins) InterceptUnary(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	b.note("begins")
	answer, err := next(ctx, request)
	if err == nil {
		// The logic may keep the one that it has given.
		found := proto.CloneOf(answer.(*booksv1.GetBookResponse))
		found.GetBook().SetTitle(found.GetBook().GetTitle() + ", second edition")
		answer = found
	}
	return answer, err
}

// What stands inside of the check sees no input that breaks the contract, and none that has not arrived.
func TestAWrongInputGoesNoFurtherThanItsCheck(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, unisono.InputCheck(), begins{seen: noted})
	there := component(t, program, logic{}.books)
	address := open(t, program, there)
	clients := everyProtocol(t, address)
	clients["through memory"] = program.Nearby(there)
	for protocol, client := range clients {
		reader := booksv1.NewBooksServiceClient(client)
		_, err := reader.GetBook(t.Context(), wanted(""))
		wrong := asError(t, err)
		if wrong.Code() != connect.CodeInvalidArgument || !strings.HasPrefix(wrong.Message(), "id: ") {
			t.Errorf("%s: %v", protocol, err)
		}
		if details := wrong.Details(); len(details) != 1 {
			t.Errorf("%s: %v", protocol, details)
		} else if said, err := connectproto.UnmarshalErrorDetail(details[0]); err != nil ||
			len(said.(*validate.Violations).GetViolations()) == 0 || said.(*validate.Violations).GetViolations()[0].GetRuleId() == "" {
			t.Errorf("%s: %v, %v", protocol, said, err)
		}
		noted.expect(t, protocol)
		answer, err := reader.GetBook(t.Context(), wanted("good"))
		if err != nil || answer.GetBook().GetTitle() != "A title, second edition" {
			t.Errorf("%s: %v, %v", protocol, answer, err)
		}
		noted.expect(t, protocol, "begins")
	}
	post(t, address+getBook, "application/json", "[")
	noted.expect(t, "a call that cannot be read")
}

// Whoever has begun something at the head of a call ends it there.
func TestACallThatCannotBeReadIsRefused(t *testing.T) {
	t.Parallel()
	noted := &seen{}
	program := around(t, minds{name: "first", seen: noted}, minds{name: "second", seen: noted})
	address := open(t, program, component(t, program, logic{}.books))
	post(t, address+getBook, "application/json", "[")
	noted.expect(t, "it cannot be read", "second refused invalid_argument of second", "first refused invalid_argument of second")
	post(t, address+getBook, "application/json", `{"id":"`+strings.Repeat("a", 5<<20)+`"}`)
	noted.expect(t, "it is too large", "second refused resource_exhausted of second", "first refused resource_exhausted of second")
	asksMCP(t, address, "tools/call", `{"name":"GetBook","arguments":{"number":"a"}}`)
	noted.expect(t, "a field that is not there", "second refused invalid_argument of second", "first refused invalid_argument of second")
	post(t, address+"/mcp", "application/json", strings.Repeat(" ", 2<<20))
	noted.expect(t, "a message that is too large", "second refused resource_exhausted of second", "first refused resource_exhausted of second")
	post(t, address+"/mcp", "application/json", "[{}]")
	noted.expect(t, "a list of messages", "second refused invalid_argument of second", "first refused invalid_argument of second")
	breakOff(t, address, "/mcp", "application/json")
	noted.expect(t, "a message that does not arrive", "second refused canceled of second", "first refused canceled of second")
}

// A rule can break only at some inputs, and then nobody knows whether this one is good.
func TestAnInputThatCannotBeCheckedGoesNoFurther(t *testing.T) {
	t.Parallel()
	options := &descriptorpb.MessageOptions{}
	proto.SetExtension(options, validate.E_Message, validate.MessageRules_builder{
		Cel: []*validate.Rule{validate.Rule_builder{Id: proto.String("shelf.number"), Expression: proto.String("int(this.shelf) > 0")}.Build()},
	}.Build())
	file := made(&descriptorpb.FileDescriptorProto{
		Name: proto.String("shelf.proto"), Syntax: proto.String("proto3"), MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Shelf"), Options: options, Field: []*descriptorpb.FieldDescriptorProto{{
				Name: proto.String("shelf"), Number: proto.Int32(1),
				Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum(), Label: descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL.Enum(),
			}},
		}},
	})
	shelf := dynamicpb.NewMessage(file.Messages().Get(0))
	shelf.Set(shelf.Descriptor().Fields().Get(0), protoreflect.ValueOfString(private))
	works := func(context.Context, proto.Message) (proto.Message, error) {
		t.Error("the logic gets it")
		return shelf, nil
	}
	_, err := unisono.InputCheck().InterceptUnary(t.Context(), &unisono.Call{Path: "/library.Shelf"}, shelf, works)
	if said := asError(t, err); said.Code() != connect.CodeInternal || said.Message() != "The input cannot be checked." {
		t.Error(err)
	}
	if len(logged.lines(t, map[string]string{"part": "unisono/limits", "method": "/library.Shelf", "msg": "an input cannot be checked"})) == 0 {
		t.Error("the log says nothing of it")
	}
}

// speaks writes into the log while it works.
type speaks struct {
	booksv1.UnimplementedBooksServiceHandler
	books booksv1.BooksServiceClient
	log   *slog.Logger
	says  []any
}

func (s speaks) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }

func (s speaks) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	s.log.With("shelf", "3").InfoContext(ctx, "at work", append(s.says, "id", request.GetId())...)
	if s.books == nil {
		return logic{}.GetBook(ctx, wanted("good"))
	}
	return s.books.GetBook(ctx, request)
}

// numbers is how many calls have been given one. The log is that of all tests, however often they run.
var numbers atomic.Int64

func aNumber() string { return fmt.Sprintf("%032x", numbers.Add(1)) }

// A call has one number in every program that it goes through, and every line of it has that.
func TestTheLogHasALineForEachCall(t *testing.T) {
	t.Parallel()
	var lines journalOfTests
	log := slog.New(unisono.NewLogHandler(slog.NewJSONHandler(&lines, nil)))
	program := around(t, unisono.LogCalls(unisono.WithWrongFields()), unisono.InputCheck())
	quiet := around(t, unisono.LogCalls(), unisono.InputCheck())
	there := component(t, program, speaks{log: log}.component)
	for way, neighbour := range everyWay(t, program, there) {
		address := open(t, program, component(t, program, speaks{books: booksv1.NewBooksServiceClient(neighbour), log: log}.component))
		for protocol, client := range everyProtocol(t, address) {
			number := aNumber()
			chain := func(next connect.ClientFunc) connect.ClientFunc {
				return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
					info, _ := connect.CallInfoForClientContext(ctx)
					info.RequestHeader().Set("Traceparent", "00-"+number+"-b7ad6b7169203331-01")
					return next(ctx, spec)
				}
			}
			reader := booksv1.NewBooksServiceClient(connect.NewClient(transport{client}, chain))
			if _, err := reader.GetBook(t.Context(), wanted("good")); err != nil {
				t.Errorf("%s, %s: %v", way, protocol, err)
			}
			said := lines.lines(t, map[string]string{"msg": "at work", "shelf": "3", "method": getBook, "trace": number})
			if len(said) != 2 {
				t.Errorf("%s, %s: %d lines of the work", way, protocol, len(said))
			}
			// The address of MCP has none of its own when all went well.
			said = logged.lines(t, map[string]string{"part": "unisono/log", "trace": number})
			if len(said) != 2 || said[0]["msg"] != "answered" || said[0]["method"] != getBook || said[0]["code"] != "ok" || said[0]["ms"] == "" {
				t.Errorf("%s, %s: %v", way, protocol, said)
			}
		}
	}
	for _, one := range []struct {
		program         *unisono.Program
		id, code, wrong string
	}{
		{program, "", "invalid_argument", "id: string.min_len; id: string.pattern"},
		{quiet, "", "invalid_argument", ""},
		{program, "own-time", "deadline_exceeded", ""},
	} {
		ctx, info := connect.NewClientContext(t.Context())
		number := aNumber()
		info.RequestHeader().Set("Traceparent", "00-"+number+"-b7ad6b7169203331-01")
		reader := booksv1.NewBooksServiceClient(one.program.Nearby(component(t, one.program, logic{}.books)))
		if _, err := reader.GetBook(ctx, wanted(one.id)); err == nil {
			t.Error("no error")
		}
		said := logged.lines(t, map[string]string{"part": "unisono/log", "trace": number})
		if len(said) != 1 || said[0]["code"] != one.code || said[0]["wrong"] != one.wrong || said[0]["method"] != getBook {
			t.Errorf("%q", said)
		}
	}
	ctx, info := connect.NewClientContext(t.Context())
	number, slow := aNumber(), waits{begun: make(chan struct{})}
	info.RequestHeader().Set("Traceparent", "00-"+number+"-b7ad6b7169203331-01")
	ctx, leave := context.WithCancel(ctx)
	go func() { <-slow.begun; leave() }()
	_, _ = booksv1.NewBooksServiceClient(program.Nearby(component(t, program, slow.component))).GetBook(ctx, wanted("good"))
	// Whoever has gone does not wait for the method to notice it.
	var said []map[string]string
	for range 200 {
		if said = logged.lines(t, map[string]string{"msg": "stopped", "trace": number, "code": "canceled"}); len(said) > 0 {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	if len(said) != 1 {
		t.Errorf("%v", said)
	}
	// A line that says one of them itself keeps it.
	var own journalOfTests
	log = slog.New(unisono.NewLogHandler(slog.NewJSONHandler(&own, nil))).With("shop", "7")
	asked := speaks{log: log, says: []any{"method", "mine", "trace", "none"}}
	if _, err := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, asked.component))).GetBook(t.Context(), wanted("good")); err != nil {
		t.Error(err)
	}
	log.InfoContext(t.Context(), "outside of any call")
	if text := own.text.String(); strings.Count(text, `"method"`) != 1 || strings.Count(text, `"trace"`) != 1 ||
		len(own.lines(t, map[string]string{"method": "mine", "trace": "none", "shop": "7"})) != 1 {
		t.Error(text)
	}
	// A message to the address of MCP that ends badly has a line, and one that brings no number gets one.
	address := open(t, program, there)
	post(t, address+"/mcp", "application/json", "[")
	post(t, address+getBook, "application/json", `{"id":"good"}`)
	if said := logged.lines(t, map[string]string{"part": "unisono/log", "method": "/mcp", "code": "invalid_argument"}); len(said) == 0 || len(said[0]["trace"]) != 32 {
		t.Errorf("%v", said)
	}
	if said := lines.lines(t, map[string]string{"msg": "at work", "id": "good"}); len(said) == 0 || len(said[len(said)-1]["trace"]) != 32 {
		t.Errorf("%v", said)
	}
}
