package connectmcp

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"math"
	"net/http"
	"runtime/debug"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
)

// NewHandler answers MCP for the methods of a server of Connect, at the address where it is put:
// `mux.Handle("/mcp", handler)`. MCP gives an agent the name and the version of the program.
//
// The descriptions are what protoc-gen-unisono writes, `<name>.mcp.json`: the methods that are
// tools, and those that tell events. They may speak of more: what is taken is that whose methods the
// server has. A program with the transport of this package calls the other methods too, and an agent
// does not hear of them. What the contract says of a service that has tools or events is a part of the
// instructions of the server.
//
// A description may say that the work of a tool goes on after the answer, and which other method tells how it
// stands. A client that knows the tasks of MCP gets one then, and each time that it asks for it, that method is
// called in the name of whoever asks. One that has subscribed to an event asks what is new every few seconds, and
// each time the method that tells it is called in the same way. Nothing of either is kept here, so any program with
// the same method answers.
//
// It fails when a description cannot be read, when two methods would be one tool or one event, or when work goes on
// in a method that the server does not have.
//
// Everybody who asks gets the same tools and events, unless whoever stands before the handler says otherwise:
// [WithVisible]. Nor can an agent hear events over a stream, unless whoever stands there lets it: [WithEventStreams].
//
// A message has 1 MiB at most, unless whoever stands before the handler says otherwise: [WithLargestMessage].
//
// A call passes the interceptors of the server, as one over any other protocol does. The limits
// that a contract sets with protovalidate stand in the schemas that an agent gets, and nothing here
// checks them: that is done by an interceptor of the server, for every protocol.
func NewHandler(server *connect.Server, name, version string, descriptions ...[]byte) (http.Handler, error) {
	offered := &offer{server: server, methods: map[string]connect.Spec{}, tools: map[string]bool{}, goesOn: map[string]*goesOn{}}
	for spec := range server.Specs() {
		offered.methods[spec.Procedure] = spec
	}
	agents := mcp.NewServer(&mcp.Implementation{Name: name, Version: version}, &mcp.ServerOptions{
		// Whoever stands in between and keeps a list may not give it to somebody else.
		SetCacheable: func(_ context.Context, _ mcp.Request, how *mcp.Cacheable) { how.CacheScope = "private" },
		// By itself the SDK promises to tell when the list changes, and nothing here does.
		Capabilities: &mcp.ServerCapabilities{Tools: &mcp.ToolCapabilities{}},
		// The whole list comes at once: a mark for the next page has the name of a tool in it, which may be hidden.
		PageSize: math.MaxInt32,
	})
	for _, written := range descriptions {
		if err := offered.take(agents, written); err != nil {
			return nil, err
		}
	}
	if len(offered.goesOn) > 0 {
		if err := offered.addTasks(agents); err != nil {
			return nil, err
		}
	}
	if len(offered.events) > 0 {
		if err := offered.addEvents(agents); err != nil {
			return nil, err
		}
	}
	// The last one stands outside of the others.
	agents.AddReceivingMiddleware(offered.showing)
	agents.AddReceivingMiddleware(offered.calling)
	agents.AddReceivingMiddleware(knowing)
	answers := mcp.NewStreamableHTTPHandler(func(*http.Request) *mcp.Server { return agents }, &mcp.StreamableHTTPOptions{
		Stateless:    true,
		JSONResponse: true,
		// Which names the server is reached by, only the proxies before it know. What the check of
		// them is for, a page in a browser that calls a server on the same machine, the check of
		// the origin keeps out.
		DisableLocalhostProtection:   true,
		PropagateRequestCancellation: true,
		// [limited] does it, which knows how much this one may bring.
		MaxRequestBodyBytes: -1,
	})
	return refusePages(limited(refuseStrangers(answers))), nil
}

// An offer is all that is there for whoever sends a message.
type offer struct {
	server *connect.Server
	// Every method by its path, also one that is no tool.
	methods map[string]connect.Spec
	about   []service
	// By the names of the tools.
	tools  map[string]bool
	goesOn map[string]*goesOn
	events []*event
}

// take adds the tools and the events of a description whose methods the server has.
func (o *offer) take(to *mcp.Server, written []byte) error {
	var read description
	if err := json.Unmarshal(written, &read); err != nil {
		return fmt.Errorf("the description of the tools cannot be read: %w", err)
	}
	// Those of its methods that are tools or events.
	var told []string
	for _, tool := range read.Tools {
		method, named := tool.Meta[methodKey].(string)
		if !named {
			return fmt.Errorf("the description of the tools cannot be read: %s does not name its method", tool.Name)
		}
		spec, found := o.methods[method]
		if !found {
			continue
		}
		if spec.StreamType != connect.StreamTypeUnary {
			return fmt.Errorf("%s streams, and a tool of MCP does not", method)
		}
		if o.tools[tool.Name] {
			return fmt.Errorf("two methods would be one tool of MCP: %s", tool.Name)
		}
		var input schema
		if err := add(to, &mcp.Tool{
			Name:         tool.Name,
			Description:  tool.Description,
			InputSchema:  tool.InputSchema,
			OutputSchema: tool.OutputSchema,
			Annotations:  tool.Annotations,
			Meta:         tool.Meta,
		}, func(ctx context.Context, asked *mcp.CallToolRequest) (*mcp.CallToolResult, error) {
			return o.call(ctx, spec, &serverStream{codec: fromAgents, input: asked.Params.Arguments, schema: &input}), nil
		}); err != nil {
			return err
		}
		if err := json.Unmarshal(tool.InputSchema, &input); err != nil {
			return fmt.Errorf("the description of the tools cannot be read: the input of %s: %w", tool.Name, err)
		}
		how, err := readGoesOn(tool.Name, tool.Meta)
		if err != nil {
			return err
		}
		if how != nil {
			if goes, found := o.methods[how.In]; !found || goes.StreamType != connect.StreamTypeUnary {
				return fmt.Errorf("%s goes on in %s, and there is no such method", tool.Name, how.In)
			}
			o.goesOn[tool.Name] = how
		}
		o.tools[tool.Name] = true
		told = append(told, method)
	}
	for _, described := range read.Events {
		one, err := readEvent(described)
		if err != nil {
			return err
		}
		spec, found := o.methods[one.method]
		if !found {
			continue
		}
		if spec.StreamType != connect.StreamTypeUnary {
			return fmt.Errorf("%s streams, and an event of MCP does not", one.method)
		}
		if slices.ContainsFunc(o.events, func(other *event) bool { return other.name == one.name }) {
			return fmt.Errorf("two methods would be one event of MCP: %s", one.name)
		}
		o.events = append(o.events, one)
		if !slices.Contains(told, one.method) {
			told = append(told, one.method)
		}
	}
	for _, one := range read.Services {
		methods := slices.DeleteFunc(slices.Clone(told), func(method string) bool { return !strings.HasPrefix(method, "/"+one.Name+"/") })
		if len(methods) > 0 {
			o.about = append(o.about, service{one.Instructions, methods})
		}
	}
	return nil
}

// calling answers the calls of programs, and makes a task of work that goes on after the answer.
func (o *offer) calling(next mcp.MethodHandler) mcp.MethodHandler {
	return func(ctx context.Context, method string, request mcp.Request) (mcp.Result, error) {
		asked, isCall := request.(*mcp.CallToolRequest)
		if !isCall || asked.Params == nil {
			return next(ctx, method, request)
		}
		name, named := asked.Params.Meta[methodKey].(string)
		if spec, found := o.methods[name]; found && spec.StreamType == connect.StreamTypeUnary {
			return o.call(ctx, spec, &serverStream{codec: fromPrograms, input: asked.Params.Arguments}), nil
		}
		if named {
			return nil, invalid("There is no such method.")
		}
		if !o.tools[asked.Params.Name] {
			return nil, invalid("There is no such tool.")
		}
		said, err := next(ctx, method, request)
		result, isWhole := said.(*mcp.CallToolResult)
		how := o.goesOn[asked.Params.Name]
		if err != nil || !isWhole || how == nil || !senderOf(ctx).can(ofTasks) {
			return said, err
		}
		// An error has none, and so begins nothing.
		output, _ := result.StructuredContent.(json.RawMessage)
		if task, begun := how.begun(asked.Params.Name, output); begun {
			return task, nil
		}
		return said, nil
	}
}

// A description is what protoc-gen-unisono writes of a contract.
type description struct {
	Services []struct {
		Name         string `json:"name"`
		Instructions string `json:"instructions"`
	} `json:"services"`
	Tools []struct {
		Name         string               `json:"name"`
		Description  string               `json:"description"`
		InputSchema  json.RawMessage      `json:"inputSchema"`
		OutputSchema json.RawMessage      `json:"outputSchema"`
		Annotations  *mcp.ToolAnnotations `json:"annotations"`
		Meta         mcp.Meta             `json:"_meta"`
	} `json:"tools"`
	Events []json.RawMessage `json:"events"`
}

// A service is what an agent is told of one before it looks at anything of it, and those of its methods that are tools
// or events.
type service struct {
	instructions string
	methods      []string
}

// add gives the server a tool. The SDK panics when its description is not whole.
func add(tools *mcp.Server, tool *mcp.Tool, handler mcp.ToolHandler) (err error) {
	defer func() {
		if why := recover(); why != nil {
			err = fmt.Errorf("the description of the tools cannot be read: %v", why)
		}
	}()
	tools.AddTool(tool, handler)
	return nil
}

// refusePages keeps out what a browser sends: it names an origin, and none is allowed.
func refusePages(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Origin") != "" {
			http.Error(w, "A page in a browser may not call this address.", http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// largestMessage is the most bytes that a message may bring, when nobody says it otherwise. What is larger goes over
// Connect.
const largestMessage = 1 << 20

type largestKey struct{}

// WithLargestMessage lets whoever stands before the handler take messages of up to so many bytes instead of 1 MiB. A
// larger one is refused with 413. What is made of its JSON may take a hundred times as much memory.
func WithLargestMessage(ctx context.Context, bytes int) context.Context {
	return context.WithValue(ctx, largestKey{}, bytes)
}

func limited(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		most, isSaid := r.Context().Value(largestKey{}).(int)
		if !isSaid {
			most = largestMessage
		}
		changed := *r
		changed.Body = http.MaxBytesReader(w, r.Body, int64(most))
		next.ServeHTTP(w, &changed)
	})
}

// A refusal says that whoever calls has to sign in. MCP wants it as an answer of HTTP and not of
// the tool, or an agent does not begin to sign in.
type refusal struct {
	// Up to MCP 2025-03-26 several messages may come as one, and are answered at the same time.
	mu      sync.Mutex
	err     *connect.Error
	headers *connect.Header
	// The status of HTTP that the answer of MCP has, when it is another one than the SDK gives it.
	status int
	// A stream that begins in the place of the answer.
	stream *stream
}

// with lets the answer of MCP go out with this status.
func (r *refusal) with(status int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.status = status
}

// goesOn lets a stream begin. The SDK makes one of no answer to a method that it does not know.
func (r *refusal) goesOn(begins *stream) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.stream = begins
}

func (r *refusal) begins() *stream {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.stream
}

// is keeps the first one.
func (r *refusal) is(err *connect.Error, headers *connect.Header) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.err == nil {
		r.err, r.headers = err, headers
	}
}

type (
	refusalKey struct{}
	// Under it stands the address of whoever calls.
	peerKey struct{}
)

func refuseStrangers(next http.Handler) http.Handler {
	writer := connecthttp.NewErrorWriter()
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		refused := &refusal{}
		held := &heldResponse{header: http.Header{}, status: http.StatusOK}
		ctx := context.WithValue(r.Context(), refusalKey{}, refused)
		ctx = context.WithValue(ctx, peerKey{}, r.RemoteAddr)
		next.ServeHTTP(held, r.WithContext(ctx))
		if begins := refused.begins(); begins != nil {
			begins.to = w
			begins.goOn(ctx, held.body.Bytes())
			return
		}
		refused.mu.Lock()
		defer refused.mu.Unlock()
		if refused.err == nil {
			if refused.status != 0 {
				held.status = refused.status
			}
			held.send(w)
			return
		}
		for name, values := range refused.headers.All() {
			w.Header()[http.CanonicalHeaderKey(name)] = values
		}
		// Nobody is there any more when it cannot be written.
		_ = writer.Write(w, r, refused.err)
	})
}

// A heldResponse waits until it is known that the call was not refused. An answer is one JSON.
type heldResponse struct {
	header http.Header
	status int
	body   bytes.Buffer
}

func (h *heldResponse) Header() http.Header               { return h.header }
func (h *heldResponse) WriteHeader(status int)            { h.status = status }
func (h *heldResponse) Write(content []byte) (int, error) { return h.body.Write(content) }

func (h *heldResponse) send(w http.ResponseWriter) {
	for name, values := range h.header {
		w.Header()[name] = values
	}
	w.WriteHeader(h.status)
	_, _ = h.body.WriteTo(w)
}

// call gives the answer of a method in the way of a tool.
func (o *offer) call(ctx context.Context, spec connect.Spec, stream *serverStream) *mcp.CallToolResult {
	if said := o.ask(ctx, spec, stream); said != nil {
		return &mcp.CallToolResult{
			IsError: true,
			Content: []mcp.Content{&mcp.TextContent{Text: text(said)}},
			Meta:    mcp.Meta{errorKey: toWire(said)},
		}
	}
	return &mcp.CallToolResult{
		StructuredContent: json.RawMessage(stream.output.Bytes()),
		Content:           []mcp.Content{&mcp.TextContent{Text: stream.output.String()}},
	}
}

// ask runs a method in the name of whoever has sent the message.
func (o *offer) ask(ctx context.Context, spec connect.Spec, stream *serverStream) *connect.Error {
	info := &connect.CallInfo{Spec: spec, Protocol: Protocol, Codec: connect.CodecNameJSON}
	info.PeerAddr, _ = ctx.Value(peerKey{}).(string)
	senderOf(ctx).write(info.RequestHeader())
	stream.ctx = ctx
	said := run(ctx, o.server, info, stream)
	if refused, held := ctx.Value(refusalKey{}).(*refusal); held && said != nil && said.Code() == connect.CodeUnauthenticated {
		refused.is(said, info.ResponseHeader())
	}
	return said
}

// run runs the method for as long as whoever calls waits, and gives what they may know of its
// error. The SDK runs each call in a goroutine of its own, where a panic would end the whole program:
// here it ends the call, also one of an error that breaks when it is looked at. The log says where it
// was and not with which value, for that often quotes what the code stumbled over.
func run(ctx context.Context, server *connect.Server, info *connect.CallInfo, stream *serverStream) (said *connect.Error) {
	defer func() {
		if why := recover(); why != nil {
			slog.ErrorContext(ctx, "a method panicked", "method", info.Spec.Procedure, "stack", string(debug.Stack()))
			said = connect.NewError(connect.CodeInternal, "")
		}
	}()
	if limit := info.RequestHeader().Get(timeoutHeader); limit != "" {
		milliseconds, err := strconv.ParseInt(limit, 10, 64)
		if err != nil || milliseconds < 0 || len(limit) > timeoutDigits {
			return connect.Errorf(connect.CodeInvalidArgument, "%s is no number of milliseconds: %q", timeoutHeader, limit)
		}
		limited, cancel := context.WithTimeout(ctx, time.Duration(milliseconds)*time.Millisecond)
		defer cancel()
		ctx, stream.ctx = limited, limited
	}
	if err := server.Call(ctx, info.Spec.Procedure, info, stream); err != nil {
		return told(err)
	}
	return nil
}

// text tells an agent of an error: its code, its name when it has the standard detail for one, and
// what the method says.
func text(err *connect.Error) string {
	told := err.Code().String()
	for _, detail := range err.Details() {
		if message, err := connectproto.UnmarshalErrorDetail(detail); err == nil {
			if info, named := message.(*errdetails.ErrorInfo); named {
				told += " (" + info.GetReason() + ")"
				break
			}
		}
	}
	if err.Message() != "" {
		told += ": " + err.Message()
	}
	return told
}

// A serverStream is one call of a tool: one message in, one out.
type serverStream struct {
	ctx   context.Context //nolint:containedctx // A stream lives as long as its call.
	codec jsonCodec
	input json.RawMessage
	// Schema is what an agent has read of the input, and wrong what it has done against it, when that is known already.
	schema *schema
	wrong  string
	read   bool
	output bytes.Buffer
}

func (s *serverStream) Receive(message any) error {
	if s.read {
		return io.EOF
	}
	s.read = true
	// No method runs with that. But the call has passed all that stands around the method by now, so whoever has to sign
	// in hears that first.
	if s.wrong != "" {
		return connect.NewError(connect.CodeInvalidArgument, s.wrong)
	}
	if len(s.input) == 0 {
		s.input = json.RawMessage("{}")
	}
	if err := s.codec.UnmarshalRead(s.ctx, bytes.NewReader(s.input), message); err != nil {
		if s.schema != nil {
			if wrong := s.schema.unknownField(s.input); wrong != "" {
				return connect.NewError(connect.CodeInvalidArgument, wrong)
			}
		}
		return connect.Errorf(connect.CodeInvalidArgument, "The input cannot be read: %s", err)
	}
	return nil
}

// The error names what the caller has sent, which can be as long as they like.
const longestReason = 500

func shortened(reason string) string {
	if len(reason) <= longestReason {
		return reason
	}
	return strings.ToValidUTF8(reason[:longestReason], "") + "…"
}

func (s *serverStream) SendHeaders() error { return nil }

func (s *serverStream) Send(message any) error {
	return s.codec.MarshalWrite(s.ctx, &s.output, message)
}
