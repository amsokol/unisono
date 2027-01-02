// Package unisono makes a program of components: each is described by a contract, calls the others by
// theirs, and does not know whether they live in the same program. It is built on connect-go: a component
// is services as connect-go registers them, and the way to a neighbour is a client of connect-go.
package unisono

import (
	"fmt"
	"net/http"
	"strings"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// A Program is what all components of a program have in common.
type Program struct {
	name, version string
	contracts     []Contract
	extensions    []Extension
	methods       methods
	mcp           string
	bounds        bounds
	places        *places
	// streams are the places of those who listen from outside.
	streams *places
	// agents has room for as many as may hear events over a stream.
	agents chan struct{}
	ends   ends
	// serving counts the addresses at which it answers.
	serving atomic.Int64
}

// A Component is one that is ready to answer.
type Component struct {
	program *Program
	// It has all that stands around the methods.
	services *connect.Server
}

// An Option sets what a program has otherwise by itself.
type Option func(*Program) error

// WithMCPAt answers MCP at this address instead of `/mcp`, such as `/mcp/library` when a gateway has
// several programs behind it.
//
// It is a path such as `/mcp/library`: letters, digits and `-`, `.`, `_`, `~` between single slashes, none
// at the end, and no `.` or `..` alone. With another one the program does not start.
func WithMCPAt(address string) Option {
	return func(program *Program) error {
		if !isPath(address) {
			return noAddressForMCP(address)
		}
		program.mcp = address
		return nil
	}
}

// NewProgram makes a program with its name and version, the contracts of all its components and of all
// their neighbours, and the extensions: the first of them stands outside of all others, at every call.
//
// It gives an error when nobody carries an option of a contract out, when a rule of a contract cannot be
// applied, or when an extension wants more of a contract.
func NewProgram(name, version string, contracts []Contract, extensions []Extension, options ...Option) (*Program, error) {
	known, err := read(contracts, extensions)
	if err != nil {
		return nil, err
	}
	program := &Program{
		name: name, version: version, contracts: contracts, extensions: extensions, methods: known, mcp: "/mcp",
		bounds: usual, ends: newEnds(),
		places:  &places{what: "calls", free: make(chan struct{}, 100), toWait: 10 * time.Second},
		streams: &places{what: "streams", free: make(chan struct{}, 1000)},
	}
	for _, set := range options {
		if err := set(program); err != nil {
			return nil, err
		}
	}
	program.places.asking = make(chan struct{}, max(1, cap(program.places.free)/forAgents))
	return program, nil
}

// Component makes a component of services, each registered as connect-go has it:
//
//	func (s *Shelf) Books(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }
//
//	readers, err := program.Component(shelf.Books)
//
// It gives an error when the program was not given the contract of a service. connect-go panics when a
// service is there twice.
func (p *Program) Component(services ...func(*connect.Server)) (*Component, error) {
	// An error can break too, when it is looked at, so whoever looks at it stands inside of what ends a panic.
	server := connect.NewServer(p.around, p.panics, p.problems, p.answers)
	for _, register := range services {
		register(server)
	}
	component := &Component{p, server}
	if err := p.knows(component); err != nil {
		return nil, err
	}
	return component, nil
}

// knows refuses a component whose contract the program was not given, and keeps of the others which methods are here.
func (p *Program) knows(component *Component) error {
	for spec := range component.services.Specs() {
		method, known := p.methods[spec.Procedure]
		if !known {
			return fmt.Errorf("the program does not know the contract of %s", strings.TrimPrefix(spec.Procedure, "/"))
		}
		method.here.Store(true)
	}
	return nil
}

// Open opens components to everybody who reaches the program: over Connect, gRPC and gRPC-Web at
// `/<package>.<Service>/<Method>`, and over MCP at `/mcp`, or where [WithMCPAt] has it. A component that is
// not named here is only there for its neighbours in the program.
//
// The application puts its own addresses there too, such as "/" or "GET /" for its pages. The ServeMux panics
// at one that would fit those of the program as well as others, such as "/{a}/{b}". A service that is in no
// contract of the program is left to the application.
//
// [Program.Serve] answers with what it gives. A server of the application's own can do so too: gRPC needs HTTP/2, which
// that speaks without TLS only when it is told to, `server.Protocols.SetUnencryptedHTTP2(true)`, and SetHTTP1 with it
// for all the others. How long a call may take to arrive, and its answer to be taken, is said with [WithTimeForACall],
// and the ReadTimeout and the WriteTimeout of the server do not count for it.
//
// It gives an error when the program was not given the contract of a component, when two methods would be
// one, or one tool of MCP, or when MCP and a method have the same address.
func (p *Program) Open(components ...*Component) (*http.ServeMux, error) {
	open := connect.NewServer()
	taken := map[string]bool{}
	var methods []*Method
	for _, component := range components {
		if err := p.knows(component); err != nil {
			return nil, err
		}
		for spec := range component.services.Specs() {
			switch path := spec.Procedure; {
			case path == p.mcp:
				return nil, noAddressForMCP(p.mcp)
			case taken[path]:
				return nil, fmt.Errorf("two components have the method %s", path)
			}
			taken[spec.Procedure] = true
			methods = append(methods, p.methods[spec.Procedure])
			open.Register(connect.Method{Spec: spec, Handler: component.answer})
		}
	}
	descriptions := make([][]byte, 0, len(p.contracts))
	for _, contract := range p.contracts {
		descriptions = append(descriptions, []byte(contract.Tools))
	}
	agents, err := connectmcp.NewHandler(open, p.name, p.version, descriptions...)
	if err != nil {
		return nil, err
	}
	routes := http.NewServeMux()
	connecthttp.Mount(onlyMethods{p, routes}, open, p.bounds.codecs(), p.bounds.largest(), fromOneKiB())
	for service := range p.methods.services() {
		handle(routes, fmt.Sprintf("/%s/", service), http.HandlerFunc(p.refuse))
	}
	handle(routes, p.mcp, p.gate(methods, agents))
	return routes, nil
}

// handle takes the two verbs of Connect and of MCP, each by itself. A pattern for all verbs would leave the
// application none for one verb alone, such as "GET /": the ServeMux takes no two of which each fits
// something that the other does not.
func handle(routes *http.ServeMux, path string, handler http.Handler) {
	for _, verb := range []string{http.MethodGet, http.MethodPost} {
		routes.Handle(verb+" "+path, handler)
	}
}

// onlyMethods takes the methods from connecthttp, but not what it answers where none is: it says 501 there,
// and 404 is what holds for an address.
type onlyMethods struct {
	program *Program
	routes  *http.ServeMux
}

func (o onlyMethods) Handle(pattern string, handler http.Handler) {
	if !strings.HasSuffix(pattern, "/") {
		handle(o.routes, pattern, o.program.arrives(pattern, handler))
	}
}

// protocols knows by the head of a call in which form its caller reads an error.
var protocols = connecthttp.NewErrorWriter()

// refuse says in the way of the protocol that asks that there is no such method, also of one that the
// program does not open.
func (p *Program) refuse(writer http.ResponseWriter, request *http.Request) {
	_, answer := p.newArrival(writer, request, light)
	// Nothing is left to do for whoever does not take it.
	_ = protocols.Write(insteadOf{answer, http.StatusNotImplemented, http.StatusNotFound}, request,
		connect.NewError(connect.CodeUnimplemented, "There is no such method."))
}

// insteadOf puts another status in the place of one that Connect has for an error.
type insteadOf struct {
	http.ResponseWriter

	of, status int
}

func (i insteadOf) WriteHeader(status int) {
	if status == i.of {
		status = i.status
	}
	i.ResponseWriter.WriteHeader(status)
}

func noAddressForMCP(address string) error {
	return fmt.Errorf("MCP needs an address of its own below that of the program, such as /mcp, and this is %q", address)
}

// isPath tells whether it is an address below that of a program: `/mcp`, `/mcp/library`.
func isPath(address string) bool {
	names, below := strings.CutPrefix(address, "/")
	if !below {
		return false
	}
	for name := range strings.SplitSeq(names, "/") {
		if name == "" || name == "." || name == ".." || strings.ContainsFunc(name, isOdd) {
			return false
		}
	}
	return true
}

func isOdd(one rune) bool {
	plain := 'a' <= one && one <= 'z' || 'A' <= one && one <= 'Z' || '0' <= one && one <= '9' ||
		strings.ContainsRune("-._~", one)
	return !plain
}
