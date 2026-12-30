package connectmcp

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"runtime/debug"
	"strconv"
	"strings"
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
// A call passes the interceptors of the server, as one over any other protocol does. The limits
// that a contract sets with protovalidate stand in the schemas that an agent gets, and nothing here
// checks them: that is done by an interceptor of the server, for every protocol.
func NewHandler(server *connect.Server, name, version string, descriptions ...[]byte) (http.Handler, error) {
	has := map[string]connect.Spec{}
	for spec := range server.Specs() {
		has[spec.Procedure] = spec
	}
	var described []description
	var about []string
	for _, written := range descriptions {
		var read description
		if err := json.Unmarshal(written, &read); err != nil {
			return nil, fmt.Errorf("the description of the tools cannot be read: %w", err)
		}
		described = append(described, read)
		about = append(about, read.about(has)...)
	}
	tools := mcp.NewServer(&mcp.Implementation{Name: name, Version: version}, &mcp.ServerOptions{
		Instructions: strings.Join(about, "\n\n"),
	})
	tools.AddReceivingMiddleware(func(next mcp.MethodHandler) mcp.MethodHandler {
		return func(ctx context.Context, method string, request mcp.Request) (mcp.Result, error) {
			asked, isCall := request.(*mcp.CallToolRequest)
			if !isCall || asked.Params == nil {
				return next(ctx, method, request)
			}
			name, named := asked.Params.Meta[methodKey].(string)
			if spec, found := has[name]; found && spec.StreamType == connect.StreamTypeUnary {
				return call(server, spec, ofProgram)(ctx, asked)
			}
			if named {
				return nil, &jsonrpc.Error{Code: jsonrpc.CodeInvalidParams, Message: "There is no such method."}
			}
			return next(ctx, method, request)
		}
	})
	taken := map[string]bool{}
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
			}, call(server, spec, ofAgent)); err != nil {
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
	})
	return refusePages(refuseStrangers(answers)), nil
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

// about gives what an agent is told before it looks at any tool: of each service that has some
// here.
func (d description) about(has map[string]connect.Spec) (told []string) {
	for _, service := range d.Services {
		for _, tool := range d.Tools {
			method, _ := tool.Meta[methodKey].(string)
			if _, found := has[method]; found && strings.HasPrefix(method, "/"+service.Name+"/") {
				told = append(told, service.Instructions)
				break
			}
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

// A refusal says that whoever calls has to sign in. MCP wants it as an answer of HTTP and not of
// the tool, or an agent does not begin to sign in.
type refusal struct {
	err     *connect.Error
	headers *connect.Header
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
func call(server *connect.Server, spec connect.Spec, codec *connectproto.JSONCodec) mcp.ToolHandler {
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
				refused.err, refused.headers = said, info.ResponseHeader()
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

// The codecs are the one of Connect, so an answer is the same. It passes over a field that the
// contract does not have, because whoever sent it may be a newer program. An agent has just read the
// schema, so for it the field is a mistake, and the answer would be one to another question.
var ofProgram, ofAgent = connectproto.NewJSONCodec(), strict()

func strict() *connectproto.JSONCodec {
	codec := connectproto.NewJSONCodec()
	codec.UnmarshalOptions.DiscardUnknown = false
	return codec
}

// A serverStream is one call of a tool: one message in, one out.
type serverStream struct {
	ctx    context.Context //nolint:containedctx // A stream lives as long as its call.
	codec  *connectproto.JSONCodec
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
		return connect.Errorf(connect.CodeInvalidArgument, "The input cannot be read: %s", shortened(err.Error()))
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
