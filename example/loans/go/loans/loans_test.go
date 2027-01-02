// The loans alone. Somebody else writes the books, so nothing here needs their code: a stand-in answers for them, and
// the program holds it to their contract, as it will hold the books.
package loans_test

import (
	"context"
	"path/filepath"
	"testing"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/journal/go/journal"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	"github.com/amsokol/unisono/extensions/authz/go/authz"
	"github.com/amsokol/unisono/library/go/unisono"
)

// books stands in for the neighbour. It has only the method that the loans need.
type books struct {
	booksv1.UnimplementedCopiesServiceHandler

	take func(*booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error)
}

func (b books) TakeCopy(_ context.Context, wanted *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	return b.take(wanted)
}

func (b books) copies(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, b) }

// lending gives the way to the loans in a program with these books, and what makes the context of a call by a reader. Each
// call has one of its own, because its headers go along with it.
func lending(t *testing.T, books books) (by func(reader string) context.Context, _ loansv1.LoansServiceClient) {
	t.Helper()
	issuer, key := authtest.Start(t, "test", "a-program"), authtest.NewKey("one")
	issuer.Publish(key.Published())
	signIn, err := auth.New(auth.Settings{Issuer: issuer.URL, Audience: "test", MCPAddress: "http://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	written, err := journal.Open(filepath.Join(t.TempDir(), "journal.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := written.Close(); err != nil {
			t.Error(err)
		}
	})
	// Everybody but Carl may lend a book.
	rights := authz.By(authz.CallerAlone, func(_ context.Context, asked *authz.Question) ([]string, error) {
		if asked.Caller.ID == "carl" {
			return nil, nil
		}
		return asked.Permissions, nil
	})
	program, err := unisono.NewProgram("loans", "0.0.0",
		[]unisono.Contract{booksv1.UnisonoContract(), loansv1.UnisonoContract()},
		[]unisono.Extension{signIn, written, unisono.InputCheck(), rights})
	if err != nil {
		t.Fatal(err)
	}
	copies, err := program.Component(books.copies)
	if err != nil {
		t.Fatal(err)
	}
	desk, err := program.Component(loans.NewDesk(program.Nearby(copies), unisono.Publisher[*loansv1.NewLoan]{}).Loans)
	if err != nil {
		t.Fatal(err)
	}
	by = func(reader string) context.Context {
		claims := issuer.Claims()
		claims["sub"] = reader
		ctx, call := connect.NewClientContext(t.Context())
		call.RequestHeader().Set("Authorization", "Bearer "+key.Sign(claims))
		return ctx
	}
	return by, loansv1.NewLoansServiceClient(program.Nearby(desk))
}

func dracula() *loansv1.LendBookRequest {
	return loansv1.LendBookRequest_builder{BookId: proto.String("dracula")}.Build()
}

func TestABookIsLentToWhoeverCalls(t *testing.T) {
	t.Parallel()
	by, loans := lending(t, books{take: func(wanted *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
		return booksv1.TakeCopyResponse_builder{Book: booksv1.Book_builder{
			Id: proto.String(wanted.GetId()), Title: proto.String("Dracula"), Author: proto.String("Bram Stoker"),
			Copies: proto.Int32(1), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
		}.Build()}.Build(), nil
	}})
	lent, err := loans.LendBook(by("anna"), dracula())
	if err != nil {
		t.Fatal(err)
	}
	mine, err := loans.ListLoans(by("anna"), &loansv1.ListLoansRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if all := mine.GetLoans(); len(all) != 1 || !proto.Equal(all[0], lent.GetLoan()) || all[0].GetTitle() != "Dracula" {
		t.Errorf("lent: %v\nmine: %v", lent, mine)
	}
	if theirs, err := loans.ListLoans(by("ben"), &loansv1.ListLoansRequest{}); err != nil || len(theirs.GetLoans()) != 0 {
		t.Errorf("%v, %v", theirs, err)
	}
}

func TestNoCopyIsTakenForWhoeverMayNotLend(t *testing.T) {
	t.Parallel()
	by, loans := lending(t, books{take: func(*booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
		t.Error("a copy is taken")
		return nil, connect.NewError(connect.CodeInternal, "It is not for them.")
	}})
	if _, err := loans.LendBook(by("carl"), dracula()); connect.CodeOf(err) != connect.CodePermissionDenied {
		t.Error(err)
	}
}

func TestABookWithoutACopyIsNotThere(t *testing.T) {
	t.Parallel()
	by, loans := lending(t, books{take: func(*booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
		return nil, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(
			connect.NewError(connect.CodeFailedPrecondition, "All copies are lent."))
	}})
	_, err := loans.LendBook(by("anna"), dracula())
	if problem := loansv1.LoansServiceLendBookProblemOf(err); problem != loansv1.LoansServiceLendBookProblem_BOOK_NOT_THERE {
		t.Errorf("%q: %v", problem, err)
	}
}
