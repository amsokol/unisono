// The whole library as one program. Only what is for readers is open; the copies are there for the loans alone. The letters
// have subscribed to the books and to the loans.
package main

import (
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
	returned, err := program.Publisher[*booksv1.ReturnedBook]()
	if err != nil {
		return nil, err
	}
	lent, err := program.Publisher[*loansv1.NewLoan]()
	if err != nil {
		return nil, err
	}
	shelf := books.NewShelf(returned)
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
	desk, err := program.Component(loans.NewDesk(program.Nearby(copies), lent).Loans)
	if err != nil {
		return nil, err
	}
	toBooks, toLoans := program.Nearby(readers), program.Nearby(desk)
	writes := letters.New(toBooks, time.Duration(*postTakes)*time.Millisecond)
	post, err := program.Component(writes.Letters)
	if err != nil {
		return nil, err
	}
	if err := errors.Join(program.Subscribe(toBooks, writes.Returned), program.Subscribe(toLoans, writes.Lent)); err != nil {
		return nil, err
	}
	return []*unisono.Component{readers, orders, desk, post}, nil
}
