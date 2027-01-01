package main

import (
	"context"
	"net"
	"net/http"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/example/journal/go/journal"
	lettersv1 "github.com/amsokol/unisono/example/letters/api/generated/go/library/letters/v1"
	"github.com/amsokol/unisono/example/library/go/programs"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	"github.com/amsokol/unisono/extensions/authz/go/authz"
	"github.com/amsokol/unisono/extensions/authz/go/authztest"
	"github.com/amsokol/unisono/library/go/unisono"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// serve runs the whole library at an address of its own until the test ends, and gives that address.
func serve(t *testing.T, issuer *authtest.Issuer, rights *authztest.Rights, more ...unisono.Extension) string {
	t.Helper()
	written, err := journal.Open(filepath.Join(t.TempDir(), "journal.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	program, routes, err := programs.Open("library", &programs.Arguments{
		Auth:  auth.Settings{Issuer: issuer.URL, Audience: "library", MCPAddress: "http://library.test/mcp"},
		Authz: authz.Settings{Address: rights.URL, Everything: authz.Thing{Type: "application", ID: "library"}},
	}, written, more, start)
	if err != nil {
		t.Fatal(err)
	}
	listener, err := new(net.ListenConfig).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	// The context of the test ends before its cleanup, and what is still on its way would be broken off.
	ctx, stop := context.WithCancel(context.WithoutCancel(t.Context()))
	ended := make(chan error, 1)
	go func() { ended <- program.Serve(ctx, listener, routes) }()
	t.Cleanup(func() {
		stop()
		if err := <-ended; err != nil {
			t.Error(err)
		}
		if err := written.Close(); err != nil {
			t.Error(err)
		}
	})
	return "http://" + listener.Addr().String()
}

// asked counts the calls of each method, wherever they come from.
type asked struct {
	unisono.BaseExtension

	mu    sync.Mutex
	calls map[string]int
}

func (a *asked) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.calls[call.Path]++
	return ctx, nil
}

// The letters get the book itself from the shelf, and ask nobody for it.
func TestWhoeverWaitsForABookGetsALetterWhenItIsBack(t *testing.T) {
	t.Parallel()
	issuer, key := authtest.Start(t, "library", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	rights, calls := authztest.Start(t), &asked{calls: map[string]int{}}
	rights.GiveAll()
	client := connect.NewClient(connecthttp.NewTransport(http.DefaultClient, serve(t, issuer, rights, calls)))
	loans, letters := loansv1.NewLoansServiceClient(client), lettersv1.NewLettersServiceClient(client)
	by := func(reader string) context.Context {
		claims := issuer.Claims()
		claims["sub"] = reader
		ctx, call := connect.NewClientContext(t.Context())
		call.RequestHeader().Set("Authorization", "Bearer "+key.Sign(claims))
		return ctx
	}
	// It is the only copy.
	book := proto.String("songs-of-innocence")
	if _, err := loans.LendBook(by("ben"), loansv1.LendBookRequest_builder{BookId: book}.Build()); err != nil {
		t.Fatal(err)
	}
	if _, err := letters.WaitForBook(by("anna"), lettersv1.WaitForBookRequest_builder{BookId: book}.Build()); err != nil {
		t.Fatal(err)
	}
	now, err := letters.ListLetters(by("anna"), &lettersv1.ListLettersRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := loans.ReturnBook(by("ben"), loansv1.ReturnBookRequest_builder{BookId: book}.Build()); err != nil {
		t.Fatal(err)
	}
	var come *lettersv1.ListLettersResponse
	for until := time.Now().Add(10 * time.Second); len(come.GetEvents()) == 0; time.Sleep(time.Millisecond) {
		if time.Now().After(until) {
			t.Fatal("no letter has come")
		}
		if come, err = letters.ListLetters(by("anna"), lettersv1.ListLettersRequest_builder{After: proto.String(now.GetMark())}.Build()); err != nil {
			t.Fatal(err)
		}
	}
	if one := come.GetEvents()[0]; len(come.GetEvents()) != 1 || one.GetSubject() != lettersv1.Subject_SUBJECT_BOOK_IS_BACK ||
		one.GetBookId() != *book || one.GetTitle() != "Songs of Innocence" {
		t.Errorf("the letters are %v", come)
	}
	calls.mu.Lock()
	defer calls.mu.Unlock()
	// Once in the wish of Anna, and never for the book that came back.
	if calls.calls["/library.books.v1.BooksService/ListReturnedBooks"] != 0 || calls.calls["/library.books.v1.BooksService/GetBook"] != 1 {
		t.Errorf("the calls are %v", calls.calls)
	}
}

// The program is called at its address, as whoever uses it does. Only what it promises as a whole is tested so: a rule
// of one component is tested with that component alone.
func TestABookIsLentOverEveryProtocol(t *testing.T) {
	t.Parallel()
	issuer, key := authtest.Start(t, "library", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	rights := authztest.Start(t)
	rights.GiveAll()
	address := serve(t, issuer, rights)

	// gRPC needs HTTP/2, which Go speaks without TLS only when it is told to.
	http2 := &http.Transport{Protocols: new(http.Protocols)}
	http2.Protocols.SetUnencryptedHTTP2(true)
	t.Cleanup(http2.CloseIdleConnections)
	for protocol, way := range map[string]connect.Transport{
		"Connect": connecthttp.NewTransport(http.DefaultClient, address),
		"gRPC":    connecthttp.NewTransport(&http.Client{Transport: http2}, address, connecthttp.WithGRPC()),
		"MCP":     connectmcp.NewTransport(http.DefaultClient, address+"/mcp"),
	} {
		t.Run(protocol, func(t *testing.T) {
			loans := loansv1.NewLoansServiceClient(connect.NewClient(way))
			claims := issuer.Claims()
			claims["sub"] = "a reader over " + protocol
			// Each call has a context of its own, because its headers go along with it.
			signedIn := func() context.Context {
				ctx, call := connect.NewClientContext(t.Context())
				call.RequestHeader().Set("Authorization", "Bearer "+key.Sign(claims))
				return ctx
			}
			wanted := loansv1.LendBookRequest_builder{BookId: proto.String("pride-and-prejudice")}.Build()
			lent, err := loans.LendBook(signedIn(), wanted)
			if err != nil {
				t.Fatal(err)
			}
			mine, err := loans.ListLoans(signedIn(), &loansv1.ListLoansRequest{})
			if err != nil {
				t.Fatal(err)
			}
			if all := mine.GetLoans(); len(all) != 1 || !proto.Equal(all[0], lent.GetLoan()) {
				t.Errorf("lent: %v\nmine: %v", lent, mine)
			}
			if _, err := loans.LendBook(t.Context(), wanted); connect.CodeOf(err) != connect.CodeUnauthenticated {
				t.Errorf("of whoever has not signed in: %v", err)
			}
		})
	}
}
