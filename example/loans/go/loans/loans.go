// Package loans is the logic of the loans. It calls the books and does not know where they are.
package loans

import (
	"context"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
)

// What whoever calls has not said. The contract tells of it.
const (
	// usually is for how many days a book is lent.
	usually = 14
	// usuallyTold is how many new loans are told at once.
	usuallyTold = 100
)

// Desk is where books are lent.
type Desk struct {
	copies booksv1.CopiesServiceClient
	// begun is when the program has started. All stands in memory, so the numbers begin anew then, and this tells the
	// marks and the events of now from those that somebody has from before.
	begun int64

	mu sync.Mutex
	// By the one who has the books. Nobody changes a loan.
	loans map[string][]*loansv1.Loan
	// Every loan that has begun, in that order. The mark after one is its place here, and 0 stands before all.
	all []*loansv1.NewLoan
}

// NewDesk gives a desk without loans, with the way to the books.
func NewDesk(books *connect.Client) *Desk {
	return &Desk{
		copies: booksv1.NewCopiesServiceClient(books), begun: time.Now().UnixMilli(), loans: map[string][]*loansv1.Loan{},
	}
}

// Loans is the service for readers.
func (d *Desk) Loans(server *connect.Server) { loansv1.RegisterLoansServiceHandler(server, d) }

// LendBook lends a book to whoever calls.
func (d *Desk) LendBook(ctx context.Context, request *loansv1.LendBookRequest) (*loansv1.LendBookResponse, error) {
	reader, err := auth.CallerOf(ctx)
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
	d.all = append(d.all, loansv1.NewLoan_builder{
		EventId: proto.String("loan-" + d.mark(len(d.all)+1)), HappenedAt: timestamppb.Now(), Reader: &reader.ID, Loan: loan,
	}.Build())
	return loansv1.LendBookResponse_builder{Loan: loan}.Build(), nil
}

// ReturnBook takes back a book that whoever calls has.
func (d *Desk) ReturnBook(ctx context.Context, request *loansv1.ReturnBookRequest) (*loansv1.ReturnBookResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	loan := d.end(reader.ID, request.GetBookId())
	if loan == nil {
		return nil, loansv1.LoansServiceReturnBookProblem_LOAN_NOT_FOUND.With(
			connect.NewError(connect.CodeNotFound, "Whoever calls does not have this book."))
	}
	if _, err := d.copies.ReturnCopy(ctx, booksv1.ReturnCopyRequest_builder{Id: proto.String(request.GetBookId())}.Build()); err != nil {
		// Nobody knows then whether the copy is back. The reader can try again, and at worst it is counted twice.
		d.mu.Lock()
		defer d.mu.Unlock()
		d.loans[reader.ID] = append(d.loans[reader.ID], loan)
		return nil, err
	}
	return &loansv1.ReturnBookResponse{}, nil
}

// end takes a loan of this book away from a reader, and gives nil when there is none.
func (d *Desk) end(reader, book string) *loansv1.Loan {
	d.mu.Lock()
	defer d.mu.Unlock()
	at := slices.IndexFunc(d.loans[reader], func(loan *loansv1.Loan) bool { return loan.GetBookId() == book })
	if at < 0 {
		return nil
	}
	loan := d.loans[reader][at]
	d.loans[reader] = slices.Delete(d.loans[reader], at, at+1)
	return loan
}

// ListLoans gives the books that whoever calls has now.
func (d *Desk) ListLoans(ctx context.Context, _ *loansv1.ListLoansRequest) (*loansv1.ListLoansResponse, error) {
	reader, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	return loansv1.ListLoansResponse_builder{Loans: slices.Clone(d.loans[reader.ID])}.Build(), nil
}

// ListNewLoans gives the loans that have begun since the mark that whoever calls has.
func (d *Desk) ListNewLoans(_ context.Context, request *loansv1.ListNewLoansRequest) (*loansv1.ListNewLoansResponse, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	mark := len(d.all)
	var events []*loansv1.NewLoan
	if request.HasAfter() {
		after, is := d.place(request.GetAfter())
		if !is {
			return nil, connect.NewError(connect.CodeOutOfRange, "Nobody knows any more what came after this mark.")
		}
		limit := usuallyTold
		if request.HasLimit() {
			limit = int(request.GetLimit())
		}
		mark = min(mark, after+limit)
		// Nobody changes one of them.
		events = slices.Clone(d.all[after:mark])
	}
	return loansv1.ListNewLoansResponse_builder{Events: events, Mark: proto.String(d.mark(mark))}.Build(), nil
}

func (d *Desk) mark(place int) string { return fmt.Sprintf("%d-%d", d.begun, place) }

// place is the one that a mark names, when it is one of now.
func (d *Desk) place(mark string) (int, bool) {
	begun, place, _ := strings.Cut(mark, "-")
	number, err := strconv.Atoi(place)
	return number, err == nil && begun == strconv.FormatInt(d.begun, 10) && 0 <= number && number <= len(d.all)
}
