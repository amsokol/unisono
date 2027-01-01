package programs

import (
	"errors"
	"flag"
	"fmt"
	"os"
	"strings"
	"time"

	"connectrpc.com/connect/v2"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Notices is what a program with the notices has to know besides.
type Notices struct {
	// State is the folder for the wishes and the letters. Several copies of the program may share it.
	State string
	// Client is who the program is at the issuer, for what it does in its own name, and Secret the file with the secret of
	// that client: what stands in the command line everybody on the machine can read.
	Client, Secret string
	// Every is how many milliseconds the notices wait before they ask for news again.
	Every int64
}

// WithNotices lets a program take it from the command line.
func WithNotices() *Notices {
	notices := &Notices{}
	flag.StringVar(&notices.State, "state", "", "the `folder` for the wishes and the letters; several copies of the program may share it")
	flag.StringVar(&notices.Client, "client", "", "`who` the program is at the issuer, for what it does in its own name")
	flag.StringVar(&notices.Secret, "secret", "", "the `file` with the secret of that client")
	flag.Int64Var(&notices.Every, "every", 1000, "how many `milliseconds` the notices wait before they ask for news again")
	return notices
}

// Listen lets the program hear for the notices what happens to the books and to the loans. The notices themselves only a
// program knows, so it gives what they listen with.
func (n *Notices) Listen(
	program *unisono.Program, arguments *Arguments, books, loans *connect.Client,
	returned unisono.Listener[*booksv1.ListReturnedBooksRequest, *booksv1.ListReturnedBooksResponse],
	newLoans unisono.Listener[*loansv1.ListNewLoansRequest, *loansv1.ListNewLoansResponse],
) error {
	secret, err := os.ReadFile(n.Secret)
	if err != nil {
		return fmt.Errorf("the secret of the program: %w", err)
	}
	own := auth.NewOwnToken(arguments.Auth.Issuer, n.Client, strings.TrimSpace(string(secret)))
	returned.Every = time.Duration(n.Every) * time.Millisecond
	newLoans.Every = returned.Every
	return errors.Join(
		program.Listen(own, booksv1.NewBooksServiceClient(books).ListReturnedBooks, returned),
		program.Listen(own, loansv1.NewLoansServiceClient(loans).ListNewLoans, newLoans),
	)
}
