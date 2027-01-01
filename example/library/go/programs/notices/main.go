// The notices alone. The books and the loans live in other programs: `--books http://… --loans http://…`.
package main

import (
	"flag"
	"os"

	"github.com/amsokol/unisono/example/library/go/programs"
	"github.com/amsokol/unisono/example/notices/go/notices"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() {
	books := flag.String("books", "", "the `program` with the books, such as http://127.0.0.1:9001")
	loans := flag.String("loans", "", "the `program` with the loans, such as http://127.0.0.1:9002")
	way, settings := programs.WithWay(), programs.WithNotices()
	os.Exit(programs.Run("notices", func(program *unisono.Program, arguments *programs.Arguments) ([]*unisono.Component, error) {
		toBooks, err := way.To(program, *books)
		if err != nil {
			return nil, err
		}
		toLoans, err := way.To(program, *loans)
		if err != nil {
			return nil, err
		}
		letters, err := notices.New(settings.State, toBooks)
		if err != nil {
			return nil, err
		}
		if err := settings.Listen(program, arguments, toBooks, toLoans, letters.Returned(), letters.NewLoans()); err != nil {
			return nil, err
		}
		open, err := program.Component(letters.Notices)
		return []*unisono.Component{open}, err
	}))
}
