package journal_test

import (
	"context"
	"encoding/json"
	"maps"
	"net/http"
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
	"github.com/amsokol/unisono/example/journal/go/journal"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// shelf stands in for the books. It has one of them, and as many copies as anybody wants.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler
}

func (s shelf) books(server *connect.Server)  { booksv1.RegisterBooksServiceHandler(server, s) }
func (s shelf) copies(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, s) }

func dracula() *booksv1.Book {
	return booksv1.Book_builder{
		Id: proto.String("dracula"), Title: proto.String("Dracula"), Author: proto.String("Bram Stoker"),
		Genre: booksv1.Genre_GENRE_NOVEL.Enum(), Copies: proto.Int32(1),
	}.Build()
}

func (shelf) GetBook(context.Context, *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	return booksv1.GetBookResponse_builder{Book: dracula()}.Build(), nil
}

func (shelf) TakeCopy(_ context.Context, request *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	if request.GetId() != "dracula" {
		return nil, booksv1.CopiesServiceTakeCopyProblem_BOOK_NOT_FOUND.With(connect.NewError(connect.CodeNotFound, "It is not here."))
	}
	return booksv1.TakeCopyResponse_builder{Book: dracula()}.Build(), nil
}

// open gives a program with a journal in this file, and the ways to it.
func open(t *testing.T, file string, issuer *authtest.Issuer) map[string]*connect.Client {
	t.Helper()
	signIn, err := auth.New(auth.Settings{Issuer: issuer.URL, Audience: "library", MCPAddress: "http://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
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
		[]unisono.Extension{unisono.LogCalls(), signIn, unisono.InputCheck(), kept})
	if err != nil {
		t.Fatal(err)
	}
	component, err := program.Component(shelf{}.books, shelf{}.copies)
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

// What is written to the journal is asked for even when no work is done.
func TestTheJournalHasALineForACallThatGoesNoFurther(t *testing.T) {
	t.Parallel()
	file := filepath.Join(t.TempDir(), "journal.jsonl")
	kept, err := journal.Open(file)
	if err != nil {
		t.Fatal(err)
	}
	program, err := unisono.NewProgram("books", "0.0.0", []unisono.Contract{booksv1.UnisonoContract()},
		[]unisono.Extension{lets{}, unisono.InputCheck(), kept})
	if err != nil {
		t.Fatal(err)
	}
	component, err := program.Component(shelf{}.books, shelf{}.copies)
	if err != nil {
		t.Fatal(err)
	}
	routes, err := program.Open(component)
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(routes)
	t.Cleanup(server.Close)
	for _, method := range []string{booksv1.CopiesServiceTakeCopyProcedure, booksv1.BooksServiceGetBookProcedure} {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, server.URL+method, strings.NewReader("["))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/json")
		answer, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		_ = answer.Body.Close()
	}
	// A message to the address of MCP is no call of a method.
	kept.Refused(t.Context(), &unisono.Call{Path: "/mcp"}, connect.NewError(connect.CodeUnavailable, "Too much to do."))
	if err := kept.Close(); err != nil {
		t.Fatal(err)
	}
	text, err := os.ReadFile(file)
	if expected := `{"event":"COPY_TAKEN","caller":null,"how":"invalid_argument"}` + "\n"; err != nil || string(text) != expected {
		t.Errorf("%s, %v", text, err)
	}
}

// lets carries out the option of the sign-in by letting everybody in.
type lets struct{ unisono.BaseExtension }

func (lets) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{authv1.E_Callers}
}

// It has a line for what the contract wants there and for nothing else, also when the program begins anew.
func TestTheJournalHasALineForEachEvent(t *testing.T) {
	t.Parallel()
	file := filepath.Join(t.TempDir(), "journal.jsonl")
	const number = "0af7651916cd43dd8448eb211c80319c"
	issuer, key := authtest.Start(t, "library", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	token := "Bearer " + key.Sign(issuer.Claims())
	var expected []map[string]string
	for range 2 {
		for way, client := range open(t, file, issuer) {
			copies := booksv1.NewCopiesServiceClient(client)
			for id, how := range map[string]string{"dracula": "ok", "of-nobody": "not_found", "": ""} {
				ctx, info := connect.NewClientContext(t.Context())
				info.RequestHeader().Set("Traceparent", "00-"+number+"-b7ad6b7169203331-01")
				info.RequestHeader().Set("Authorization", token)
				_, err := copies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: proto.String(id)}.Build())
				if (err == nil) != (how == "ok") {
					t.Errorf("%s, %q: %v", way, id, err)
				}
				// What breaks the contract goes no further than the check, which stands before the journal.
				if how != "" {
					expected = append(expected, map[string]string{
						"event": "COPY_TAKEN", "caller": authtest.Person, "how": how, "call": number,
					})
				}
			}
			reader := booksv1.NewBooksServiceClient(client)
			ctx, info := connect.NewClientContext(t.Context())
			info.RequestHeader().Set("Authorization", token)
			if _, err := reader.GetBook(ctx, booksv1.GetBookRequest_builder{Id: proto.String("dracula")}.Build()); err != nil {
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
