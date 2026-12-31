package connectmcp_test

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

func TestAMessageMayBeAsLargeAsIsSaid(t *testing.T) {
	t.Parallel()
	agents, err := connectmcp.NewHandler(connect.NewServer(), "library", "1.0.0")
	if err != nil {
		t.Fatal(err)
	}
	const usual = 1 << 20
	for _, most := range []int{usual, 100, 5 << 20} {
		stands := agents
		if most != usual {
			stands = http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
				agents.ServeHTTP(writer, request.WithContext(connectmcp.WithLargestMessage(request.Context(), most)))
			})
		}
		server := httptest.NewServer(stands)
		t.Cleanup(server.Close)
		const list = `{"jsonrpc":"2.0","id":1,"method":"tools/list"}`
		for more, status := range map[int]int{0: http.StatusOK, 1: http.StatusRequestEntityTooLarge} {
			text := strings.Repeat(" ", most+more-len(list)) + list
			request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, server.URL, strings.NewReader(text))
			if err != nil {
				t.Fatal(err)
			}
			request.Header.Set("Content-Type", "application/json")
			request.Header.Set("Accept", "application/json, text/event-stream")
			answer, err := http.DefaultClient.Do(request)
			if err != nil {
				t.Fatal(err)
			}
			said, _ := io.ReadAll(answer.Body)
			_ = answer.Body.Close()
			if answer.StatusCode != status {
				t.Errorf("%d and %d more: %d %s", most, more, answer.StatusCode, said)
			}
		}
	}
}

// To call again would help nobody.
func TestACallThatIsTooLargeForTheServerSaysSo(t *testing.T) {
	t.Parallel()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, long{})
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0", description(t))
	if err != nil {
		t.Fatal(err)
	}
	at := httptest.NewServer(agents)
	t.Cleanup(at.Close)
	books := booksv1.NewBooksServiceClient(connect.NewClient(connectmcp.NewTransport(http.DefaultClient, at.URL)))
	_, err = books.GetBook(t.Context(), get(strings.Repeat("x", 2<<20)))
	if said := asError(t, err); said.Code() != connect.CodeResourceExhausted || !said.IsRemote() {
		t.Errorf("%v", said)
	}
}

// long has a book with a title of 3 MiB.
type long struct {
	booksv1.UnimplementedBooksServiceHandler
}

func (long) GetBook(context.Context, *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	return booksv1.GetBookResponse_builder{
		Book: booksv1.Book_builder{Title: proto.String(strings.Repeat("x", 3<<20))}.Build(),
	}.Build(), nil
}

func TestAnAnswerMayBeAsLargeAsTheClientSays(t *testing.T) {
	t.Parallel()
	server := connect.NewServer()
	booksv1.RegisterBooksServiceHandler(server, long{})
	agents, err := connectmcp.NewHandler(server, "library", "1.0.0")
	if err != nil {
		t.Fatal(err)
	}
	program := httptest.NewServer(agents)
	t.Cleanup(program.Close)
	for _, one := range []struct {
		options []connectmcp.TransportOption
		code    connect.Code
	}{
		{nil, 0},
		{[]connectmcp.TransportOption{connectmcp.WithLargestAnswer(5 << 20)}, connect.CodeResourceExhausted},
		{[]connectmcp.TransportOption{connectmcp.WithLargestAnswer(7 << 20)}, 0},
	} {
		client := connect.NewClient(connectmcp.NewTransport(http.DefaultClient, program.URL, one.options...))
		_, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), &booksv1.GetBookRequest{})
		if (err == nil) != (one.code == 0) || err != nil && connect.CodeOf(err) != one.code {
			t.Errorf("%d options: %v, and %v is expected", len(one.options), err, one.code)
		}
	}
}
