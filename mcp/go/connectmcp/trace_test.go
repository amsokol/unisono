package connectmcp_test

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// Which chain of calls a call belongs to, the message knows better than the connection, which a gateway may have made.
func TestTheChainStandsInTheMessage(t *testing.T) {
	t.Parallel()
	const connection = "00-11111111111111111111111111111111-2222222222222222-01"
	program := begins(t, binds(), []string{look}, always(object{}))
	gateway := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		again, err := http.NewRequestWithContext(request.Context(), request.Method, program.address, request.Body)
		if err != nil {
			t.Error(err)
			return
		}
		again.Header = request.Header.Clone()
		again.Header.Set("Traceparent", connection)
		again.Header.Set("Tracestate", "of=the-connection")
		answer, err := http.DefaultClient.Do(again)
		if err != nil {
			t.Error(err)
			return
		}
		defer func() { _ = answer.Body.Close() }()
		_, _ = io.Copy(writer, answer.Body)
	}))
	t.Cleanup(gateway.Close)
	behind := &component{address: gateway.URL}
	for _, one := range []struct {
		what                 string
		meta                 object
		traceParent, inState string
	}{
		{"both", object{"traceparent": parent, "tracestate": "a=1,b=2"}, parent, "a=1,b=2"},
		{"the state of another chain is none of this one", object{"traceparent": parent}, parent, ""},
		{"the message says nothing of it", object{"traceparent": nil, "tracestate": "a=1"}, connection, "of=the-connection"},
		{"no text", object{"traceparent": 7, "tracestate": "a=1"}, "", "a=1"},
		{"nothing for a header", object{"traceparent": parent, "tracestate": "a=1\r\nb: c"}, parent, ""},
		{"no letters of ASCII", object{"traceparent": parent, "tracestate": "ä=1"}, parent, ""},
	} {
		behind.sends(t, message{
			method: "tools/call", names: []string{"GetBinding"}, params: object{"name": "GetBinding", "arguments": object{}, "_meta": one.meta},
		})
		calls := program.since()
		if len(calls) != 1 {
			t.Fatalf("%s: %v", one.what, calls)
		}
		if chain, state := calls[0].header.Get("Traceparent"), calls[0].header.Get("Tracestate"); chain != one.traceParent || state != one.inState {
			t.Errorf("%s: %q, %q", one.what, chain, state)
		}
	}
}

// Whoever reads the message alone finds the chain there.
func TestAProgramWritesTheChainIntoTheMessage(t *testing.T) {
	t.Parallel()
	for _, said := range []map[string]string{{}, {"traceparent": parent}, {"traceparent": parent, "tracestate": "a=1,b=2"}} {
		var message struct {
			Params struct {
				Meta map[string]any `json:"_meta"`
			} `json:"params"`
		}
		server := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
			if err := json.NewDecoder(request.Body).Decode(&message); err != nil {
				t.Error(err)
			}
			for name, value := range said {
				if strings.Join(request.Header.Values(name), ",") != value {
					t.Errorf("the headers: %v", request.Header)
				}
			}
			_, _ = io.WriteString(writer, `{"result":{"structuredContent":{}}}`)
		}))
		t.Cleanup(server.Close)
		books := booksv1.NewBooksServiceClient(connect.NewClient(connectmcp.NewTransport(http.DefaultClient, server.URL)))
		ctx, info := connect.NewClientContext(t.Context())
		for name, value := range said {
			info.RequestHeader().Set(name, value)
		}
		// Several headers of this name are one, and who has added them need not know of each other.
		if state := said["tracestate"]; state != "" {
			info.RequestHeader().SetValues("tracestate", strings.Split(state, ","))
		}
		if _, err := books.GetBook(ctx, get(novel)); err != nil {
			t.Fatal(err)
		}
		for _, name := range []string{"traceparent", "tracestate"} {
			if value, _ := message.Params.Meta[name].(string); value != said[name] || (message.Params.Meta[name] != nil) != (said[name] != "") {
				t.Errorf("%v: %v", said, message.Params.Meta)
			}
		}
		if version, _ := message.Params.Meta["io.modelcontextprotocol/protocolVersion"].(string); !strings.HasPrefix(version, "20") {
			t.Errorf("the rest of it: %v", message.Params.Meta)
		}
	}
}
