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

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/example/journal/go/journal"
	lettersv1 "github.com/amsokol/unisono/example/letters/api/generated/go/library/letters/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/authz/go/authz"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetry"
	"github.com/amsokol/unisono/library/go/unisono"
)

// Arguments are what every program has to know.
type Arguments struct {
	// Listen is the address at which the program answers.
	Listen string
	// Auth says which tokens are good.
	Auth auth.Settings
	// Authz says who decides who may do what.
	Authz authz.Settings
	// Journal is the file of the journal.
	Journal string
	// Telemetry is the collector of OpenTelemetry that gets the steps of the calls and the log. When it is empty they go
	// nowhere else.
	Telemetry string
}

// A Work puts the components together and says which of them are open.
type Work func(program *unisono.Program) (open []*unisono.Component, err error)

const version = "0.0.0"

// Run runs a program from its command line to its last word, and gives what it says to the system when it ends. A
// program may take more arguments: they stand in `flag` before.
func Run(name string, work Work) int {
	var arguments Arguments
	flag.StringVar(&arguments.Listen, "listen", "", "the `address` at which the program answers")
	flag.StringVar(&arguments.Auth.MCPAddress, "mcp-address", "",
		"the `address` under which agents reach MCP, such as https://library.example/mcp")
	flag.StringVar(&arguments.Auth.Issuer, "issuer", "", "`who` issues the tokens, as the tokens name it")
	flag.StringVar(&arguments.Auth.Audience, "audience", "", "for `whom` a token has to be meant")
	flag.StringVar(&arguments.Authz.Address, "authz", "",
		"the `address` of whoever decides who may do what, by AuthZEN, such as https://rights.example")
	arguments.Authz.Everything = authz.Thing{Type: "application", ID: "library"}
	flag.StringVar(&arguments.Journal, "journal", "", "the `file` of the journal")
	flag.StringVar(&arguments.Telemetry, "telemetry", "",
		"the `collector` of OpenTelemetry that gets the steps of the calls and the log, such as http://localhost:4318")
	flag.Parse()
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := seen(ctx, name, &arguments, work); err != nil {
		fmt.Fprintf(os.Stderr, "%s: %v\n", name, err)
		return 1
	}
	return 0
}

// seen runs a program with its log, and with the way to the collector when it has one.
func seen(ctx context.Context, name string, arguments *Arguments, work Work) error {
	var log slog.Handler = slog.NewTextHandler(os.Stdout, nil)
	var extensions []unisono.Extension
	if arguments.Telemetry != "" {
		sends, err := telemetry.Start(telemetry.Settings{Address: arguments.Telemetry, Name: name, Version: version})
		if err != nil {
			return err
		}
		defer sends.Finish()
		log = sends.LogHandler(log)
		// Before the lines of the calls, so that each belongs to its step.
		extensions = append(extensions, sends.Calls())
	}
	slog.SetDefault(slog.New(unisono.NewLogHandler(log)))
	return run(ctx, name, arguments, extensions, work)
}

func run(ctx context.Context, name string, arguments *Arguments, extensions []unisono.Extension, work Work) (err error) {
	// Go takes an empty one for every address that the machine has.
	if arguments.Listen == "" {
		return errors.New("the address at which the program answers is not said: --listen")
	}
	written, err := journal.Open(arguments.Journal)
	if err != nil {
		return fmt.Errorf("the journal: %w", err)
	}
	defer func() { err = errors.Join(err, written.Close()) }()
	program, routes, err := Open(name, arguments, written, extensions, work)
	if err != nil {
		return err
	}
	listener, err := new(net.ListenConfig).Listen(ctx, "tcp", arguments.Listen)
	if err != nil {
		return fmt.Errorf("the address: %w", err)
	}
	return program.Serve(ctx, listener, routes)
}

// Open puts a program together, so that a test has the same one as whoever runs it, and gives what it serves.
func Open(name string, arguments *Arguments, written *journal.Journal, extensions []unisono.Extension, work Work,
) (*unisono.Program, *http.ServeMux, error) {
	signIn, err := auth.New(arguments.Auth)
	if err != nil {
		return nil, nil, err
	}
	rights, err := authz.New(arguments.Authz)
	if err != nil {
		return nil, nil, err
	}
	program, err := unisono.NewProgram(name, version,
		[]unisono.Contract{booksv1.UnisonoContract(), loansv1.UnisonoContract(), lettersv1.UnisonoContract()},
		// The rights behind the check, so that nobody is asked about a book whose number is none.
		append(extensions, unisono.LogCalls(), signIn, written, unisono.InputCheck(), rights),
		// An agent may ask for the events, or keep a connection open and hear of them.
		unisono.WithEventStreams(100))
	if err != nil {
		return nil, nil, err
	}
	open, err := work(program)
	if err != nil {
		return nil, nil, err
	}
	routes, err := program.Open(open...)
	if err != nil {
		return nil, nil, err
	}
	routes.Handle(signIn.Metadata())
	return program, routes, nil
}
