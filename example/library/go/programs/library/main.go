// The whole library as one program. Only what is for readers is open; the copies are there for the loans alone.
package main

import (
	"os"

	"github.com/amsokol/unisono/example/books/go/books"
	"github.com/amsokol/unisono/example/library/go/programs"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/example/notices/go/notices"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() {
	settings := programs.WithNotices()
	os.Exit(programs.Run("library", func(program *unisono.Program, arguments *programs.Arguments) ([]*unisono.Component, error) {
		return start(program, arguments, settings)
	}))
}

func start(program *unisono.Program, arguments *programs.Arguments, settings *programs.Notices) ([]*unisono.Component, error) {
	shelf := books.NewShelf()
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
	desk, err := program.Component(loans.NewDesk(program.Nearby(copies)).Loans)
	if err != nil {
		return nil, err
	}
	toBooks, toLoans := program.Nearby(readers), program.Nearby(desk)
	letters, err := notices.New(settings.State, toBooks)
	if err != nil {
		return nil, err
	}
	if err := settings.Listen(program, arguments, toBooks, toLoans, letters.Returned(), letters.NewLoans()); err != nil {
		return nil, err
	}
	writes, err := program.Component(letters.Notices)
	return []*unisono.Component{readers, orders, desk, writes}, err
}
