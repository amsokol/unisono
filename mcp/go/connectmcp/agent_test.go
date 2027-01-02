package connectmcp_test

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/types/known/structpb"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// An object is one of JSON.
type object = map[string]any

const (
	older  = "2025-11-25"
	parent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
)

// A component is made up for a test: its methods take any JSON and give any.
type component struct {
	address string

	mu    sync.Mutex
	calls []asked
}

// Asked is one call that came to it. The input is nothing when no method has read it.
type asked struct {
	method string
	input  object
	header http.Header
}

// since gives the calls that came since the last time.
func (c *component) since() []asked {
	c.mu.Lock()
	defer c.mu.Unlock()
	calls := c.calls
	c.calls = nil
	return calls
}

func handler(described object, methods []string, answers func(method string, input object) (object, error), c *component) (http.Handler, error) {
	text, err := json.Marshal(described)
	if err != nil {
		return nil, err
	}
	server := connect.NewServer(func(next connect.ServerFunc) connect.ServerFunc {
		return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
			info, _ := connect.CallInfoForServerContext(ctx)
			came := asked{method: spec.Procedure, header: http.Header{}}
			for name, values := range info.RequestHeader().All() {
				came.header[http.CanonicalHeaderKey(name)] = slices.Clone(values)
			}
			c.mu.Lock()
			c.calls = append(c.calls, came)
			c.mu.Unlock()
			return next(ctx, spec, stream)
		}
	})
	for _, method := range methods {
		kind := connect.StreamTypeUnary
		if strings.HasPrefix(method, "/library.v1.Streams/") {
			kind = connect.StreamTypeServer
		}
		server.Register(connect.Method{
			Spec: connect.Spec{Procedure: method, StreamType: kind},
			Handler: func(_ context.Context, _ connect.Spec, stream connect.ServerStream) error {
				input := &structpb.Struct{}
				if err := stream.Receive(input); err != nil {
					return err
				}
				c.mu.Lock()
				c.calls[len(c.calls)-1].input = input.AsMap()
				c.mu.Unlock()
				said, err := answers(method, input.AsMap())
				if err != nil {
					return err
				}
				output, err := structpb.NewStruct(said)
				if err != nil {
					return err
				}
				return stream.Send(output)
			},
		})
	}
	return connectmcp.NewHandler(server, "library", "1.0.0", text)
}

func begins(t *testing.T, described object, methods []string, answers func(method string, input object) (object, error)) *component {
	t.Helper()
	made := &component{}
	agents, err := handler(described, methods, answers, made)
	if err != nil {
		t.Fatal(err)
	}
	program := httptest.NewServer(agents)
	t.Cleanup(program.Close)
	made.address = program.URL
	return made
}

// always gives the same answer.
func always(said object) func(string, object) (object, error) {
	return func(string, object) (object, error) { return said, nil }
}

func fails(err *connect.Error) func(string, object) (object, error) {
	return func(string, object) (object, error) { return nil, err }
}

// A message is one of an agent by the name of Anna.
type message struct {
	version, method string
	// What stands in the header Mcp-Name.
	names []string
	// What the agent knows.
	extensions []string
	params     object
}

// sends gives the status of HTTP, and what has come.
func (c *component) sends(t *testing.T, one message) (int, object) {
	t.Helper()
	status, came := c.hears(t, one)
	var said object
	if err := json.Unmarshal(came, &said); err != nil {
		t.Fatalf("%s: %d %s", one.method, status, came)
	}
	return status, said
}

// hears gives the answer to it letter by letter.
func (c *component) hears(t *testing.T, one message) (int, []byte) {
	t.Helper()
	response, err := http.DefaultClient.Do(one.to(t.Context(), t, c.address))
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = response.Body.Close() }()
	came, err := io.ReadAll(response.Body)
	if err != nil {
		t.Fatal(err)
	}
	return response.StatusCode, came
}

// to is the message on its way.
func (one message) to(ctx context.Context, t *testing.T, address string) *http.Request {
	t.Helper()
	if one.version == "" {
		one.version = newest
	}
	knows := object{}
	for _, name := range one.extensions {
		knows[name] = object{}
	}
	always := object{
		"io.modelcontextprotocol/protocolVersion":    one.version,
		"io.modelcontextprotocol/clientInfo":         object{"name": "agent", "version": "1"},
		"io.modelcontextprotocol/clientCapabilities": object{"extensions": knows},
		"traceparent": parent,
	}
	params := object{"_meta": always}
	for name, value := range one.params {
		if meta, isMeta := value.(object); isMeta && name == "_meta" {
			for name, value := range meta {
				always[name] = value
				if value == nil {
					delete(always, name)
				}
			}
			continue
		}
		params[name] = value
	}
	text, err := json.Marshal(object{"jsonrpc": "2.0", "id": 1, "method": one.method, "params": params})
	if err != nil {
		t.Fatal(err)
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, address, bytes.NewReader(text))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "Authorization": "Bearer of-anna",
		"Mcp-Protocol-Version": one.version, "Mcp-Method": one.method,
	} {
		request.Header.Set(name, value)
	}
	request.Header["Mcp-Name"] = one.names
	return request
}

// sendsNothing sends a message without parameters, and gives the status of HTTP.
func (c *component) sendsNothing(t *testing.T, method, version string) int {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, c.address, strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"`+method+`"}`))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "Mcp-Protocol-Version": version, "Mcp-Method": method,
	} {
		request.Header.Set(name, value)
	}
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	_ = response.Body.Close()
	return response.StatusCode
}

// in gives what stands in an answer under these names, one inside of the other.
func in(said any, names ...string) any {
	for _, name := range names {
		fields, _ := said.(object)
		said = fields[name]
	}
	return said
}

// codeIn gives the number of an error of MCP, and 0 when there is none.
func codeIn(said object) float64 {
	code, _ := in(said, "error", "code").(float64)
	return code
}

// isOfAnna looks whether a call came in the name of the agent, as a part of its chain.
func isOfAnna(t *testing.T, call asked) {
	t.Helper()
	if call.header.Get("Authorization") != "Bearer of-anna" || call.header.Get("Traceparent") != parent {
		t.Errorf("not in the name of the agent: %v", call.header)
	}
}
