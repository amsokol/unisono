package main

import (
	"context"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/example/journal/go/journal"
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
func serve(t *testing.T, issuer *authtest.Issuer, key *authtest.Key, rights *authztest.Rights) string {
	t.Helper()
	written, err := journal.Open(filepath.Join(t.TempDir(), "journal.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	const client, secret = "library-notices", "a secret of the test"
	issuer.Know(client, secret, key, time.Hour)
	file := filepath.Join(t.TempDir(), "secret")
	if err := os.WriteFile(file, []byte(secret), 0o600); err != nil {
		t.Fatal(err)
	}
	program, routes, err := programs.Open("library", &programs.Arguments{
		Auth:  auth.Settings{Issuer: issuer.URL, Audience: "library", MCPAddress: "http://library.test/mcp"},
		Authz: authz.Settings{Address: rights.URL, Everything: authz.Thing{Type: "application", ID: "library"}},
	}, written, nil, func(program *unisono.Program, arguments *programs.Arguments) ([]*unisono.Component, error) {
		return start(program, arguments, &programs.Notices{State: t.TempDir(), Client: client, Secret: file})
	})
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

// The program is called at its address, as whoever uses it does. Only what it promises as a whole is tested so: a rule
// of one component is tested with that component alone.
func TestABookIsLentOverEveryProtocol(t *testing.T) {
	t.Parallel()
	issuer, key := authtest.Start(t, "library", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	rights := authztest.Start(t)
	rights.GiveAll()
	address := serve(t, issuer, key, rights)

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
