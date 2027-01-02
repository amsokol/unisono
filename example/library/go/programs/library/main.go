// The whole library as one program. Only what is for readers is open: the copies are there for the loans alone, and what is
// lent for the letters, which have subscribed to it and to the books that come back.
package main

import (
	"context"
	"errors"
	"flag"
	"os"
	"time"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/books/go/books"
	"github.com/amsokol/unisono/example/letters/go/letters"
	"github.com/amsokol/unisono/example/library/go/programs"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/library/go/unisono"
)

// postTakes is how many milliseconds the post takes for a letter. The letters of the example never leave it.
var postTakes = flag.Int64("post-takes", 0, "how many `milliseconds` the post takes for a letter")

func main() { os.Exit(programs.Run("library", start)) }

func start(program *unisono.Program) ([]*unisono.Component, error) {
	shelf := books.NewShelf(program.Publisher[*booksv1.ReturnedBook]())
	readers, err := program.Component(shelf.Books)
	if err != nil {
		return nil, err
	}
	copies, err := program.Component(shelf.Copies)
	if err != nil {
		return nil, err
	}
	orders, err := program.Component(books.NewOrders().Orders)
	if err != nil {
		return nil, err
	}
	desk := loans.NewDesk(program.Nearby(copies), program.Publisher[*loansv1.NewLoan]())
	lends, err := program.Component(desk.Loans)
	if err != nil {
		return nil, err
	}
	news, err := program.Component(desk.News)
	if err != nil {
		return nil, err
	}
	toBooks, toNews := booksv1.NewBooksServiceClient(program.Nearby(readers)), loansv1.NewLoanNewsServiceClient(program.Nearby(news))
	writes := letters.New(program.Nearby(readers), time.Duration(*postTakes)*time.Millisecond)
	post, err := program.Component(writes.Letters)
	if err != nil {
		return nil, err
	}
	ctx := context.Background()
	if err := errors.Join(
		program.Subscribe(ctx, toBooks.WatchReturns, &booksv1.WatchReturnsRequest{}, writes.Returned),
		program.Subscribe(ctx, toNews.WatchLoans, &loansv1.WatchLoansRequest{}, writes.Lent),
	); err != nil {
		return nil, err
	}
	return []*unisono.Component{readers, orders, lends, post}, nil
}
