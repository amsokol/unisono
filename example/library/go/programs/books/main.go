// The books alone. The copies are open too: the loans live in another program and take them.
package main

import (
	"os"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/books/go/books"
	"github.com/amsokol/unisono/example/library/go/programs"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() { os.Exit(programs.Run("books", start)) }

func start(program *unisono.Program) ([]*unisono.Component, error) {
	returned, err := program.Publisher[*booksv1.ReturnedBook]()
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
	return []*unisono.Component{readers, copies, orders}, nil
}
