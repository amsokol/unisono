// Package loans is the logic of the loans. It calls the books and does not know where they are.
package loans

import (
	"context"
	"slices"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
)

// usually is for how many days a book is lent when whoever calls does not say it. The contract tells of it.
const usually = 14

// Desk is where books are lent.
type Desk struct {
	copies booksv1.CopiesServiceClient

	mu sync.Mutex
	// By the one who has the books. Nobody changes a loan.
	loans map[string][]*loansv1.Loan
}

// NewDesk gives a desk without loans, with the way to the books.
func NewDesk(books *connect.Client) *Desk {
	return &Desk{copies: booksv1.NewCopiesServiceClient(books), loans: map[string][]*loansv1.Loan{}}
}

// Loans is the service for readers.
func (d *Desk) Loans(server *connect.Server) { loansv1.RegisterLoansServiceHandler(server, d) }

// LendBook lends a book to whoever calls.
func (d *Desk) LendBook(ctx context.Context, request *loansv1.LendBookRequest) (*loansv1.LendBookResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	days := time.Duration(usually)
	if request.HasDays() {
		days = time.Duration(request.GetDays())
	}
	taken, err := d.copies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: proto.String(request.GetBookId())}.Build())
	if err != nil {
		// Without `default`, so that the linter tells of one more when the books learn it.
		switch booksv1.CopiesServiceTakeCopyProblemOf(err) {
		case booksv1.CopiesServiceTakeCopyProblem_BOOK_NOT_FOUND, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT:
			return nil, loansv1.LoansServiceLendBookProblem_BOOK_NOT_THERE.With(
				connect.NewError(connect.CodeFailedPrecondition, "The library does not have this book now."))
		}
		return nil, err
	}
	loan := loansv1.Loan_builder{
		BookId: proto.String(taken.GetBook().GetId()),
		Title:  proto.String(taken.GetBook().GetTitle()),
		Due:    &timestamppb.Timestamp{Seconds: time.Now().Add(days * 24 * time.Hour).Unix()},
	}.Build()
	d.mu.Lock()
	defer d.mu.Unlock()
	d.loans[reader.ID] = append(d.loans[reader.ID], loan)
	return loansv1.LendBookResponse_builder{Loan: loan}.Build(), nil
}

// ListLoans gives the books that whoever calls has now.
func (d *Desk) ListLoans(ctx context.Context, _ *loansv1.ListLoansRequest) (*loansv1.ListLoansResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	return loansv1.ListLoansResponse_builder{Loans: slices.Clone(d.loans[reader.ID])}.Build(), nil
}
