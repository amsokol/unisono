// The loans alone. The books live in another program: `--books http://…`.
package main

import (
	"flag"
	"os"

	"github.com/amsokol/unisono/example/library/go/programs"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() {
	books := flag.String("books", "", "the `program` with the books, such as http://127.0.0.1:9001")
	way := programs.WithWay()
	os.Exit(programs.Run("loans", func(program *unisono.Program, _ *programs.Arguments) ([]*unisono.Component, error) {
		neighbour, err := way.To(program, *books)
		if err != nil {
			return nil, err
		}
		desk, err := program.Component(loans.NewDesk(neighbour).Loans)
		if err != nil {
			return nil, err
		}
		return []*unisono.Component{desk}, nil
	}))
}
