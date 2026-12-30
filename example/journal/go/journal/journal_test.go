package journal_test

import (
	"encoding/json"
	"maps"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/books/go/books"
	"github.com/amsokol/unisono/example/journal/go/journal"
	signinv1 "github.com/amsokol/unisono/library/go/generated/unisono/signin/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// everybody lets every caller do what the contract keeps for some.
type everybody struct{ unisono.BaseExtension }

func (everybody) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{signinv1.E_Callers}
}

// open gives a program with a journal in this file, and the ways to it.
func open(t *testing.T, file string) map[string]*connect.Client {
	t.Helper()
	kept, err := journal.Open(file)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := kept.Close(); err != nil {
			t.Error(err)
		}
	})
	program, err := unisono.NewProgram("books", "0.0.0", []unisono.Contract{booksv1.UnisonoContract()},
		[]unisono.Extension{unisono.LogCalls(), everybody{}, unisono.InputCheck(), kept})
	if err != nil {
		t.Fatal(err)
	}
	shelf := books.NewShelf()
	component, err := program.Component(shelf.Books, shelf.Copies)
	if err != nil {
		t.Fatal(err)
	}
	routes, err := program.Open(component)
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(routes)
	t.Cleanup(server.Close)
	ways := map[string]*connect.Client{"memory": program.Nearby(component)}
	for name, way := range map[string][]unisono.Way{"Connect": nil, "MCP": {unisono.OverMCP("/mcp")}} {
		there, err := program.At(server.URL, way...)
		if err != nil {
			t.Fatal(err)
		}
		ways[name] = there
	}
	return ways
}

// It has a line for what the contract wants there and for nothing else, also when the program begins anew.
func TestTheJournalHasALineForEachEvent(t *testing.T) {
	t.Parallel()
	file := filepath.Join(t.TempDir(), "journal.jsonl")
	const number = "0af7651916cd43dd8448eb211c80319c"
	var expected []map[string]string
	for range 2 {
		for way, client := range open(t, file) {
			copies := booksv1.NewCopiesServiceClient(client)
			for id, how := range map[string]string{"pride-and-prejudice": "ok", "of-nobody": "not_found", "": ""} {
				ctx, info := connect.NewClientContext(t.Context())
				info.RequestHeader().Set("Traceparent", "00-"+number+"-b7ad6b7169203331-01")
				_, err := copies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: proto.String(id)}.Build())
				if (err == nil) != (how == "ok") {
					t.Errorf("%s, %q: %v", way, id, err)
				}
				// What breaks the contract goes no further than the check, which stands before the journal.
				if how != "" {
					expected = append(expected, map[string]string{"event": "COPY_TAKEN", "how": how, "call": number})
				}
			}
			reader := booksv1.NewBooksServiceClient(client)
			if _, err := reader.GetBook(t.Context(), booksv1.GetBookRequest_builder{Id: proto.String("dracula")}.Build()); err != nil {
				t.Errorf("%s: %v", way, err)
			}
		}
	}
	text, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	var lines []map[string]string
	for line := range strings.Lines(string(text)) {
		var read map[string]string
		if err := json.Unmarshal([]byte(line), &read); err != nil {
			t.Fatal(err)
		}
		lines = append(lines, read)
	}
	if !slices.EqualFunc(lines, expected, maps.Equal[map[string]string]) {
		t.Errorf("expected: %v\nwritten:  %v", expected, lines)
	}
}
