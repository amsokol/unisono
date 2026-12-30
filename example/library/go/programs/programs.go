// Package programs is what the programs of the library have in common: the command line, the extensions, and how one
// runs until it is told to stop.
package programs

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/journal/go/journal"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Arguments are what every program has to know.
type Arguments struct {
	// Listen is the address at which the program answers.
	Listen string
	// SignIn says which tokens are good.
	SignIn signin.Settings
	// Journal is the file of the journal.
	Journal string
}

// A Work puts the components together and says which of them are open.
type Work func(program *unisono.Program) (open []*unisono.Component, err error)

// Run runs a program from its command line to its last word, and gives what it says to the system when it ends. A
// program may take more arguments: they stand in `flag` before.
func Run(name string, work Work) int {
	var arguments Arguments
	flag.StringVar(&arguments.Listen, "listen", "", "the `address` at which the program answers")
	flag.StringVar(&arguments.SignIn.MCPAddress, "mcp-address", "",
		"the `address` under which agents reach MCP, such as https://library.example/mcp")
	flag.StringVar(&arguments.SignIn.Issuer, "issuer", "", "`who` issues the tokens, as the tokens name it")
	flag.StringVar(&arguments.SignIn.Audience, "audience", "", "for `whom` a token has to be meant")
	flag.StringVar(&arguments.Journal, "journal", "", "the `file` of the journal")
	flag.Parse()
	slog.SetDefault(slog.New(unisono.NewLogHandler(slog.NewTextHandler(os.Stdout, nil))))
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, name, &arguments, work); err != nil {
		fmt.Fprintf(os.Stderr, "%s: %v\n", name, err)
		return 1
	}
	return 0
}

func run(ctx context.Context, name string, arguments *Arguments, work Work) (err error) {
	// Go takes an empty one for every address that the machine has.
	if arguments.Listen == "" {
		return errors.New("the address at which the program answers is not said: --listen")
	}
	signIn, err := signin.New(arguments.SignIn)
	if err != nil {
		return err
	}
	written, err := journal.Open(arguments.Journal)
	if err != nil {
		return fmt.Errorf("the journal: %w", err)
	}
	defer func() { err = errors.Join(err, written.Close()) }()
	program, err := unisono.NewProgram(name, "0.0.0",
		[]unisono.Contract{booksv1.UnisonoContract(), loansv1.UnisonoContract()},
		[]unisono.Extension{unisono.LogCalls(), signIn, written, unisono.InputCheck()})
	if err != nil {
		return err
	}
	open, err := work(program)
	if err != nil {
		return err
	}
	routes, err := program.Open(open...)
	if err != nil {
		return err
	}
	routes.Handle(signIn.Metadata())
	return serve(ctx, arguments.Listen, routes)
}

// serve answers until the program is told to stop, and then ends what it has begun.
func serve(ctx context.Context, address string, routes http.Handler) error {
	listener, err := new(net.ListenConfig).Listen(ctx, "tcp", address)
	if err != nil {
		return fmt.Errorf("the address: %w", err)
	}
	var protocols http.Protocols
	protocols.SetHTTP1(true)
	protocols.SetUnencryptedHTTP2(true)
	server := &http.Server{Handler: routes, Protocols: &protocols, ReadHeaderTimeout: 10 * time.Second}
	served := make(chan error, 1)
	go func() { served <- server.Serve(listener) }()
	select {
	case err := <-served:
		return err
	case <-ctx.Done():
		ending, end := context.WithTimeout(context.WithoutCancel(ctx), 20*time.Second)
		defer end()
		return server.Shutdown(ending)
	}
}
