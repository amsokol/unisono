// The loans alone. The books live in another program: `--books http://…`.
package main

import (
	"flag"
	"fmt"
	"os"

	"github.com/amsokol/unisono/example/library/go/programs"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/example/loans/go/loans"
	"github.com/amsokol/unisono/library/go/unisono"
)

func main() {
	books := flag.String("books", "", "the `program` with the books, such as http://127.0.0.1:9001")
	over := flag.String("over", "", "`what` the books are called over: http1, http2, grpc or mcp; without it that is Connect over HTTP/1.1")
	os.Exit(programs.Run("loans", func(program *unisono.Program) ([]*unisono.Component, error) {
		var ways []unisono.Way
		switch *over {
		case "":
		case "http1":
			ways = append(ways, unisono.OverHTTP1())
		case "http2":
			ways = append(ways, unisono.OverHTTP2())
		case "grpc":
			ways = append(ways, unisono.OverGRPC())
		case "mcp":
			ways = append(ways, unisono.OverMCP("/mcp"))
		default:
			return nil, fmt.Errorf("--over is http1, http2, grpc or mcp, and this is %q", *over)
		}
		neighbour, err := program.At(*books, ways...)
		if err != nil {
			return nil, err
		}
		lent, err := program.Publisher[*loansv1.NewLoan]()
		if err != nil {
			return nil, err
		}
		desk, err := program.Component(loans.NewDesk(neighbour, lent).Loans)
		if err != nil {
			return nil, err
		}
		return []*unisono.Component{desk}, nil
	}))
}
