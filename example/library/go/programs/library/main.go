// The whole library as one program. Only what is for readers is open; the copies are there for the loans alone.
package main

import (
	"os"

	"github.com/amsokol/unisono/example/books/go/books"
	"github.com/amsokol/unisono/example/library/go/programs"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() { os.Exit(programs.Run("library", start)) }

func start(program *unisono.Program) ([]*unisono.Component, error) {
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
	return []*unisono.Component{readers, orders, desk}, nil
}
