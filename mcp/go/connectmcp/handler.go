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
	"strconv"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
)

// NewHandler answers MCP for the methods of a server of Connect, at the address where it is put:
// `mux.Handle("/mcp", handler)`. MCP gives an agent the name and the version of the program.
//
// The descriptions are what protoc-gen-unisono writes, `<name>.mcp.json`: the methods that are
// tools. They may speak of more: those tools are taken whose methods the server has. A program with
// the transport of this package calls the other methods too, and an agent does not hear of them.
// What the contract says of a service that has tools is a part of the instructions of the server.
//
// Everybody who asks gets the same tools, unless whoever stands before the handler says otherwise: [WithVisible].
//
// A message has 4 MiB at most, unless whoever stands before the handler says otherwise: [WithLargestMessage].
//
// A call passes the interceptors of the server, as one over any other protocol does. The limits
// that a contract sets with protovalidate stand in the schemas that an agent gets, and nothing here
// checks them: that is done by an interceptor of the server, for every protocol.
func NewHandler(server *connect.Server, name, version string, descriptions ...[]byte) (http.Handler, error) {
	has := map[string]connect.Spec{}
	for spec := range server.Specs() {
		has[spec.Procedure] = spec
	}
	var described []description
	var about []service
	for _, written := range descriptions {
		var read description
		if err := json.Unmarshal(written, &read); err != nil {
			return nil, fmt.Errorf("the description of the tools cannot be read: %w", err)
		}
		described = append(described, read)
		about = append(about, read.about(has)...)
	}
	taken := map[string]bool{}
	tools := mcp.NewServer(&mcp.Implementation{Name: name, Version: version}, &mcp.ServerOptions{
		// Whoever stands in between and keeps a list may not give it to somebody else.
		SetCacheable: func(_ context.Context, _ mcp.Request, how *mcp.Cacheable) { how.CacheScope = "private" },
		// By itself the SDK promises to tell when the list changes, and nothing here does.
		Capabilities: &mcp.ServerCapabilities{Tools: &mcp.ToolCapabilities{}},
		// The whole list comes at once: a mark for the next page has the name of a tool in it, which may be hidden.
		PageSize: math.MaxInt32,
	})
	// It stands inside of the one below, which answers the calls.
	tools.AddReceivingMiddleware(showing(about))
	tools.AddReceivingMiddleware(func(next mcp.MethodHandler) mcp.MethodHandler {
		return func(ctx context.Context, method string, request mcp.Request) (mcp.Result, error) {
			asked, isCall := request.(*mcp.CallToolRequest)
			if !isCall || asked.Params == nil {
				return next(ctx, method, request)
			}
			name, named := asked.Params.Meta[methodKey].(string)
			if spec, found := has[name]; found && spec.StreamType == connect.StreamTypeUnary {
				return call(server, spec, fromPrograms)(ctx, asked)
			}
			if named {
				return nil, &jsonrpc.Error{Code: jsonrpc.CodeInvalidParams, Message: "There is no such method."}
			}
			if !taken[asked.Params.Name] {
				return nil, &jsonrpc.Error{Code: jsonrpc.CodeInvalidParams, Message: "There is no such tool."}
			}
			return next(ctx, method, request)
		}
	})
	for _, description := range described {
		for _, tool := range description.Tools {
			method, named := tool.Meta[methodKey].(string)
			if !named {
				return nil, fmt.Errorf("the description of the tools cannot be read: %s does not name its method", tool.Name)
			}
			spec, found := has[method]
			if !found {
				continue
			}
			if spec.StreamType != connect.StreamTypeUnary {
				return nil, fmt.Errorf("%s streams, and a tool of MCP does not", method)
			}
			if taken[tool.Name] {
				return nil, fmt.Errorf("two methods would be one tool of MCP: %s", tool.Name)
			}
			taken[tool.Name] = true
			if err := add(tools, &mcp.Tool{
				Name:         tool.Name,
				Description:  tool.Description,
				InputSchema:  tool.InputSchema,
				OutputSchema: tool.OutputSchema,
				Annotations:  tool.Annotations,
				Meta:         tool.Meta,
			}, call(server, spec, fromAgents)); err != nil {
				return nil, err
			}
		}
	}
	answers := mcp.NewStreamableHTTPHandler(func(*http.Request) *mcp.Server { return tools }, &mcp.StreamableHTTPOptions{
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
}

// A service is what an agent is told of one before it looks at any tool, and those of its methods that are tools.
type service struct {
	instructions string
	methods      []string
}

// about gives each service that has some here.
func (d description) about(has map[string]connect.Spec) (told []service) {
	for _, one := range d.Services {
		var methods []string
		for _, tool := range d.Tools {
			method, _ := tool.Meta[methodKey].(string)
			if _, found := has[method]; found && strings.HasPrefix(method, "/"+one.Name+"/") {
				methods = append(methods, method)
			}
		}
		if len(methods) > 0 {
			told = append(told, service{one.Instructions, methods})
		}
	}
	return told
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

type largestKey struct{}

// WithLargestMessage lets whoever stands before the handler take messages of up to so many bytes instead of 4 MiB. A
// larger one is refused with 413. What is made of its JSON may take fifty times as much memory.
func WithLargestMessage(ctx context.Context, bytes int) context.Context {
	return context.WithValue(ctx, largestKey{}, bytes)
}

func limited(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		most, isSaid := r.Context().Value(largestKey{}).(int)
		if !isSaid {
			most = mcp.DefaultMaxRequestBodyBytes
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
		refused.mu.Lock()
		defer refused.mu.Unlock()
		if refused.err == nil {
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

// call makes a tool of a method. The codec reads the input.
func call(server *connect.Server, spec connect.Spec, codec jsonCodec) mcp.ToolHandler {
	return func(ctx context.Context, asked *mcp.CallToolRequest) (*mcp.CallToolResult, error) {
		info := &connect.CallInfo{Spec: spec, Protocol: Protocol, Codec: connect.CodecNameJSON}
		info.PeerAddr, _ = ctx.Value(peerKey{}).(string)
		if asked.Extra != nil {
			for name, values := range asked.Extra.Header {
				info.RequestHeader().SetValues(name, values)
			}
		}
		stream := &serverStream{ctx: ctx, codec: codec, input: asked.Params.Arguments}
		if said := answer(ctx, server, info, stream); said != nil {
			if refused, held := ctx.Value(refusalKey{}).(*refusal); held && said.Code() == connect.CodeUnauthenticated {
				refused.is(said, info.ResponseHeader())
			}
			return &mcp.CallToolResult{
				IsError: true,
				Content: []mcp.Content{&mcp.TextContent{Text: text(said)}},
				Meta:    mcp.Meta{errorKey: toWire(said)},
			}, nil
		}
		return &mcp.CallToolResult{
			StructuredContent: json.RawMessage(stream.output.Bytes()),
			Content:           []mcp.Content{&mcp.TextContent{Text: stream.output.String()}},
		}, nil
	}
}

// answer runs the method for as long as whoever calls waits, and gives what they may know of its
// error. The SDK runs each call in a goroutine of its own, where a panic would end the whole program:
// here it ends the call, also one of an error that breaks when it is looked at. The log says where it
// was and not with which value, for that often quotes what the code stumbled over.
func answer(ctx context.Context, server *connect.Server, info *connect.CallInfo, stream *serverStream) (said *connect.Error) {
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
	ctx    context.Context //nolint:containedctx // A stream lives as long as its call.
	codec  jsonCodec
	input  json.RawMessage
	read   bool
	output bytes.Buffer
}

func (s *serverStream) Receive(message any) error {
	if s.read {
		return io.EOF
	}
	s.read = true
	if len(s.input) == 0 {
		s.input = json.RawMessage("{}")
	}
	if err := s.codec.UnmarshalRead(s.ctx, bytes.NewReader(s.input), message); err != nil {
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
