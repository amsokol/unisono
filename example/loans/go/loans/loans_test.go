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
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/extensions/sign-in/go/signintest"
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

// lending gives the way to the loans in a program with these books, and the context of a reader who calls.
func lending(t *testing.T, books books) (context.Context, loansv1.LoansServiceClient) {
	t.Helper()
	issuer, key := signintest.Start(t, "test", "a-program"), signintest.NewKey("one")
	issuer.Publish(key.Published())
	signIn, err := signin.New(signin.Settings{Issuer: issuer.URL, Audience: "test", MCPAddress: "http://library.test/mcp"})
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
	program, err := unisono.NewProgram("loans", "0.0.0",
		[]unisono.Contract{booksv1.UnisonoContract(), loansv1.UnisonoContract()},
		[]unisono.Extension{signIn, written, unisono.InputCheck()})
	if err != nil {
		t.Fatal(err)
	}
	copies, err := program.Component(books.copies)
	if err != nil {
		t.Fatal(err)
	}
	desk, err := program.Component(loans.NewDesk(program.Nearby(copies)).Loans)
	if err != nil {
		t.Fatal(err)
	}
	ctx, call := connect.NewClientContext(t.Context())
	call.RequestHeader().Set("Authorization", "Bearer "+key.Sign(issuer.Claims()))
	return ctx, loansv1.NewLoansServiceClient(program.Nearby(desk))
}

func dracula() *loansv1.LendBookRequest {
	return loansv1.LendBookRequest_builder{BookId: proto.String("dracula")}.Build()
}

func TestABookIsLentWhenTheLibraryHasACopy(t *testing.T) {
	t.Parallel()
	ctx, loans := lending(t, books{take: func(wanted *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
		return booksv1.TakeCopyResponse_builder{Book: booksv1.Book_builder{
			Id: proto.String(wanted.GetId()), Title: proto.String("Dracula"), Author: proto.String("Bram Stoker"),
			Copies: proto.Int32(1), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
		}.Build()}.Build(), nil
	}})
	lent, err := loans.LendBook(ctx, dracula())
	if err != nil {
		t.Fatal(err)
	}
	mine, err := loans.ListLoans(ctx, &loansv1.ListLoansRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if all := mine.GetLoans(); len(all) != 1 || !proto.Equal(all[0], lent.GetLoan()) || all[0].GetTitle() != "Dracula" {
		t.Errorf("lent: %v\nmine: %v", lent, mine)
	}
}

func TestABookWithoutACopyIsNotThere(t *testing.T) {
	t.Parallel()
	ctx, loans := lending(t, books{take: func(*booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
		return nil, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(
			connect.NewError(connect.CodeFailedPrecondition, "All copies are lent."))
	}})
	_, err := loans.LendBook(ctx, dracula())
	if problem := loansv1.LoansServiceLendBookProblemOf(err); problem != loansv1.LoansServiceLendBookProblem_BOOK_NOT_THERE {
		t.Errorf("%q: %v", problem, err)
	}
}
