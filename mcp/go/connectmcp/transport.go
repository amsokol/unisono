package connectmcp

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"path"
	"strconv"
	"strings"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// ofConnect reads what a server answers. A newer one may name a value of an enum that is not known here, and the
// program goes on without it.
var ofConnect = connectproto.NewJSONCodec()

const (
	// version is the one of MCP that the calls speak. It needs no greeting before the first call.
	version = "2026-07-28"
	// largestAnswer is the most bytes that an answer may bring, when nobody says it otherwise.
	largestAnswer = 16 << 20
)

// NewTransport carries the calls of a client of Connect to a server of MCP at this address, such
// as `http://books.test/mcp`. A tool has the name of its method, and a server of this package calls
// also those methods that are no tools.
func NewTransport(client connecthttp.HTTPClient, address string, options ...TransportOption) connect.Transport {
	made := &transport{client: client, address: address, largestAnswer: largestAnswer}
	for _, set := range options {
		set(made)
	}
	return made
}

// A TransportOption sets what a transport has otherwise by itself.
type TransportOption func(*transport)

// WithLargestAnswer takes answers of up to so many bytes instead of 16 MiB. A larger one is `resource_exhausted`. An
// answer of MCP holds the message twice, as JSON and once more as a text of it, so it has three times the bytes of the
// message, or a little more.
func WithLargestAnswer(bytes int) TransportOption {
	return func(made *transport) { made.largestAnswer = bytes }
}

type transport struct {
	client        connecthttp.HTTPClient
	address       string
	largestAnswer int
}

func (t *transport) NewClientStream(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
	if spec.StreamType != connect.StreamTypeUnary {
		return nil, ofTheWay(connect.NewError(connect.CodeUnimplemented, "A tool of MCP does not stream."))
	}
	return &clientStream{ctx: ctx, transport: t, method: spec.Procedure, tool: path.Base(spec.Procedure)}, nil
}

type clientStream struct {
	ctx       context.Context //nolint:containedctx // A stream lives as long as its call.
	transport *transport
	method    string
	tool      string
	input     bytes.Buffer
	read      bool
}

func (c *clientStream) SendHeaders() error { return nil }
func (c *clientStream) CloseSend() error   { return nil }
func (c *clientStream) Close() error       { return nil }

func (c *clientStream) Send(message any) error {
	return ofTheWay(ofConnect.MarshalWrite(c.ctx, &c.input, message))
}

func (c *clientStream) Receive(message any) error {
	if c.read {
		return io.EOF
	}
	c.read = true
	return ofTheWay(c.receive(message))
}

// ofTheWay marks an error of a call as every transport of Connect does. A server whose method gives it on
// then tells its own caller nothing of it.
func ofTheWay(err error) error {
	var said *connect.Error
	switch {
	case err == nil:
		return nil
	case !errors.As(err, &said):
		return connect.NewError(codeOf(err), err.Error()).WithCause(err).WithRemote()
	case said.IsRemote():
		return err
	default:
		return said.WithRemote()
	}
}

func (c *clientStream) receive(message any) error {
	request, err := c.request()
	if err != nil {
		return err
	}
	response, err := c.transport.client.Do(request)
	if err != nil {
		return unavailable(c.ctx, err)
	}
	defer func() { _ = response.Body.Close() }()
	if info, known := connect.CallInfoForClientContext(c.ctx); known {
		for name, values := range response.Header {
			info.ResponseHeader().SetValues(name, values)
		}
	}
	limited := http.MaxBytesReader(nil, response.Body, int64(c.transport.largestAnswer))
	var body []byte
	if strings.HasPrefix(response.Header.Get("Content-Type"), "text/event-stream") {
		body, err = fromEvents(limited)
	} else {
		body, err = io.ReadAll(limited)
	}
	if tooLarge := (*http.MaxBytesError)(nil); errors.As(err, &tooLarge) {
		return connect.NewError(connect.CodeResourceExhausted, "The answer of MCP is too large.")
	}
	if err != nil {
		return unavailable(c.ctx, err)
	}
	output, err := read(response.StatusCode, body)
	if err != nil {
		return err
	}
	return ofConnect.UnmarshalRead(c.ctx, bytes.NewReader(output), message)
}

// fromEvents gives the answer among the events of a stream. Others may come before it, such as one
// that tells of progress, and the server may leave the stream open after it.
func fromEvents(stream io.Reader) ([]byte, error) {
	lines := bufio.NewReader(stream)
	var data []byte
	for {
		line, err := lines.ReadBytes('\n')
		if err != nil {
			// An event that no empty line ends is none.
			return nil, err
		}
		line = bytes.TrimRight(line, "\r\n")
		if part, is := bytes.CutPrefix(line, []byte("data:")); is {
			data = append(append(data, bytes.TrimPrefix(part, []byte(" "))...), '\n')
		}
		if len(line) > 0 {
			continue
		}
		var message struct {
			Method *string `json:"method"`
		}
		if json.Unmarshal(data, &message) == nil && message.Method == nil {
			return data, nil
		}
		data = nil
	}
}

// request makes the call of the method one of a tool.
func (c *clientStream) request() (*http.Request, error) {
	type object = map[string]any
	meta := object{
		methodKey: c.method,
		"io.modelcontextprotocol/protocolVersion":    version,
		"io.modelcontextprotocol/clientInfo":         mcp.Implementation{Name: "connectmcp", Version: "0.0.0"},
		"io.modelcontextprotocol/clientCapabilities": object{},
	}
	info, known := connect.CallInfoForClientContext(c.ctx)
	if known {
		// Whoever reads the message alone finds the chain there.
		if parent := info.RequestHeader().Get(traceParent); parent != "" {
			meta[traceParent] = parent
		}
		// Several headers of this name are one.
		if state := strings.Join(info.RequestHeader().Values(traceState), ","); state != "" {
			meta[traceState] = state
		}
	}
	body, err := json.Marshal(object{
		"jsonrpc": "2.0",
		"id":      1,
		"method":  "tools/call",
		"params": object{
			"name":      c.tool,
			"arguments": json.RawMessage(c.input.Bytes()),
			"_meta":     meta,
		},
	})
	if err != nil {
		return nil, err
	}
	request, err := http.NewRequestWithContext(c.ctx, http.MethodPost, c.transport.address, bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	if known {
		for name, values := range info.RequestHeader().All() {
			request.Header[http.CanonicalHeaderKey(name)] = values
		}
	}
	if until, limited := c.ctx.Deadline(); limited {
		limit := strconv.FormatInt(max(time.Until(until).Milliseconds(), 1), 10)
		if len(limit) <= timeoutDigits {
			request.Header.Set(timeoutHeader, limit)
		}
	}
	request.Header.Set("Accept", "application/json, text/event-stream")
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Mcp-Protocol-Version", version)
	request.Header.Set("Mcp-Method", "tools/call")
	request.Header.Set("Mcp-Name", c.tool)
	return request, nil
}

func unavailable(ctx context.Context, err error) error {
	if over := ctx.Err(); over != nil {
		return connect.NewError(codeOf(over), over.Error()).WithCause(over)
	}
	return connect.NewError(connect.CodeUnavailable, "The server of MCP gives no answer.").WithCause(err)
}

// read gives the output of the tool, or the error that the method has made.
func read(status int, body []byte) ([]byte, error) {
	if status != http.StatusOK {
		// An error that is no answer of MCP is one of Connect, when the server has more of it.
		var wire wireError
		if json.Unmarshal(body, &wire) == nil && wire.Code != 0 {
			return nil, wire.error()
		}
		if said, refused := refusalOf(body); refused {
			return nil, said
		}
		code := connect.CodeUnavailable
		if status == http.StatusRequestEntityTooLarge {
			// It would not help to come again.
			code = connect.CodeResourceExhausted
		}
		return nil, connect.Errorf(code, "The server of MCP answers with %d.", status).WithRemote()
	}
	if said, refused := refusalOf(body); refused {
		return nil, said
	}
	var answer struct {
		Result *struct {
			StructuredContent json.RawMessage `json:"structuredContent"`
			IsError           bool            `json:"isError"`
			Content           []struct {
				Text string `json:"text"`
			} `json:"content"`
			Meta map[string]json.RawMessage `json:"_meta"`
		} `json:"result"`
	}
	if err := json.Unmarshal(body, &answer); err != nil {
		return nil, connect.NewError(connect.CodeInternal, "The answer of MCP cannot be read.").WithCause(err)
	}
	switch result := answer.Result; {
	case result == nil:
		return nil, connect.NewError(connect.CodeInternal, "The answer of MCP is empty.")
	case result.IsError:
		var wire wireError
		if json.Unmarshal(result.Meta[errorKey], &wire) == nil && wire.Code != 0 {
			return nil, wire.error()
		}
		var texts []error
		for _, content := range result.Content {
			if content.Text != "" {
				texts = append(texts, errors.New(content.Text))
			}
		}
		return nil, connect.Errorf(connect.CodeUnknown, "%v", errors.Join(texts...)).WithRemote()
	case result.StructuredContent == nil:
		return nil, connect.NewError(connect.CodeInternal, "The tool gave no JSON.")
	default:
		return result.StructuredContent, nil
	}
}

// refusalOf gives the error of JSON-RPC, when the answer is one.
func refusalOf(body []byte) (*connect.Error, bool) {
	var answer struct {
		Error *jsonrpc.Error `json:"error"`
	}
	if json.Unmarshal(body, &answer) == nil && answer.Error != nil {
		// All that is not a server that broke says that the server does not do such a call.
		code := connect.CodeUnimplemented
		if answer.Error.Code == jsonrpc.CodeInternalError {
			code = connect.CodeInternal
		}
		return connect.NewError(code, answer.Error.Message).WithRemote(), true
	}
	return nil, false
}
