package connectmcp

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"maps"
	"net/http"
	"strings"

	"connectrpc.com/connect/v2"
	"github.com/modelcontextprotocol/go-sdk/jsonrpc"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// The headers of W3C Trace Context, which a message of MCP may have in its `_meta` instead.
const traceParent, traceState = "traceparent", "tracestate"

// A sender is whoever has sent a message. What a method is asked for it, it is asked in their name.
type sender struct {
	header http.Header
	meta   mcp.Meta
	// It reads them in the message only when somebody wants to know.
	says interface {
		ProtocolVersion() string
		ClientCapabilities() *mcp.ClientCapabilities
	}
}

type senderKey struct{}

// senderOf is never nil.
func senderOf(ctx context.Context) *sender {
	if by, known := ctx.Value(senderKey{}).(*sender); known {
		return by
	}
	return &sender{}
}

// knowing tells all that answers a message who has sent it.
func knowing(next mcp.MethodHandler) mcp.MethodHandler {
	return func(ctx context.Context, method string, request mcp.Request) (mcp.Result, error) {
		by := &sender{}
		if extra := request.GetExtra(); extra != nil {
			by.header = extra.Header
		}
		if mcp.HasParams(request) {
			by.meta = request.GetParams().GetMeta()
		}
		by.says, _ = request.(interface {
			ProtocolVersion() string
			ClientCapabilities() *mcp.ClientCapabilities
		})
		return next(context.WithValue(ctx, senderKey{}, by), method, request)
	}
}

// isOlder tells whether they speak an MCP before the version that has tasks and events.
func (s *sender) isOlder() bool { return s.says == nil || s.says.ProtocolVersion() < version }

// can tells whether they know an extension of MCP. Each message says it anew.
func (s *sender) can(extension string) bool {
	if s.isOlder() {
		return false
	}
	knows := s.says.ClientCapabilities()
	return knows != nil && knows.Extensions[extension] != nil
}

// write puts their headers into those of a call. Which chain of calls it belongs to, the message knows better than
// the connection.
func (s *sender) write(header *connect.Header) {
	for name, values := range s.header {
		header.SetValues(name, values)
	}
	if _, says := s.meta[traceParent]; !says {
		return
	}
	for _, name := range []string{traceParent, traceState} {
		if said, _ := s.meta[name].(string); isInHeader(said) {
			header.Set(name, said)
		} else {
			header.Delete(name)
		}
	}
}

func isInHeader(text string) bool {
	return text != "" && !strings.ContainsFunc(text, func(one rune) bool { return one < ' ' || one > '~' })
}

// names tells whether their one header Mcp-Name has this name, as it is or in Base64, as a name with other letters
// than those of ASCII has to be. Two of them are none: whoever stands in between may go by the other one.
func (s *sender) names(name string) bool {
	all := s.header.Values("Mcp-Name")
	if len(all) != 1 {
		return false
	}
	coded, isBegun := strings.CutPrefix(all[0], "=?base64?")
	if coded, isWhole := strings.CutSuffix(coded, "?="); isBegun && isWhole {
		text, err := base64.StdEncoding.DecodeString(coded)
		return err == nil && string(text) == name
	}
	return all[0] == name
}

// params are those of a method that the SDK does not know, by their names.
type params struct {
	mcp.ParamsBase

	fields map[string]json.RawMessage
}

func (p *params) UnmarshalJSON(text []byte) error {
	if err := json.Unmarshal(text, &p.fields); err != nil {
		return err
	}
	return p.read("_meta", &p.Meta)
}

// read reads one of them. One that is not there, or null, changes nothing.
func (p *params) read(name string, into any) error {
	if p.fields[name] == nil {
		return nil
	}
	if json.Unmarshal(p.fields[name], into) != nil {
		return invalid(name + " is not what it has to be.")
	}
	return nil
}

// about gives what the message is about, by the name of the field that says it. Those in between go by the header, so
// that has to say the same.
func (p *params) about(ctx context.Context, field, what string) (string, error) {
	var name string
	if err := p.read(field, &name); err != nil {
		return "", err
	}
	if name == "" {
		return "", invalid("There has to be " + field + ", " + what + ".")
	}
	if !senderOf(ctx).names(name) {
		// The SDK answers with this status only when it finds it out itself.
		if refused, held := ctx.Value(refusalKey{}).(*refusal); held {
			refused.with(http.StatusBadRequest)
		}
		return "", &jsonrpc.Error{Code: mcp.CodeHeaderMismatch, Message: "There has to be one header Mcp-Name, with " + what + "."}
	}
	return name, nil
}

func invalid(why string) *jsonrpc.Error {
	return &jsonrpc.Error{Code: jsonrpc.CodeInvalidParams, Message: why}
}

func broken(why string) *jsonrpc.Error {
	return &jsonrpc.Error{Code: jsonrpc.CodeInternalError, Message: why}
}

// An answer is one of MCP for which the SDK has no type.
type answer struct {
	mcp.ResultBase

	fields map[string]any
}

func (a *answer) MarshalJSON() ([]byte, error) {
	fields := maps.Clone(a.fields)
	if len(a.Meta) > 0 {
		fields["_meta"] = a.Meta
	}
	return json.Marshal(fields)
}

// complete is an answer after which nothing follows.
func complete(fields map[string]any) *answer {
	fields["resultType"] = "complete"
	return &answer{fields: fields}
}

// at gives the text that stands in an answer of a method under these names, one inside of the other, and nothing when
// there is none.
func at(from json.RawMessage, names ...string) string {
	for _, name := range names {
		var fields map[string]json.RawMessage
		// What is no object has no fields.
		_ = json.Unmarshal(from, &fields)
		from = fields[name]
	}
	var text string
	_ = json.Unmarshal(from, &text)
	return text
}
