package unisono_test

import (
	"bytes"
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"log/slog"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/library/go/unisono"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// How a program behaves, whatever its components do. The logic here is written for that: it breaks in
// ways that no contract describes.

const (
	// What a caller sent, as an error or a panic would quote it.
	private  = "somebody@example.test"
	getBook  = "/library.books.v1.BooksService/GetBook"
	takeCopy = "/library.books.v1.CopiesService/TakeCopy"
)

// proxied is whether a call has come to the proxy that the environment names.
var proxied atomic.Bool

// logged is the log. It is one for all tests, and none of its lines may hold what a call says.
var logged journalOfTests

type journalOfTests struct {
	mu   sync.Mutex
	text bytes.Buffer
	// read has each line, which is taken apart once, when the first test looks for one.
	read []func() (map[string]string, error)
}

// Write is where every call of every test waits for its turn, so nobody does more there than to keep the line.
func (j *journalOfTests) Write(line []byte) (int, error) {
	own := bytes.Clone(line)
	j.mu.Lock()
	defer j.mu.Unlock()
	j.read = append(j.read, sync.OnceValues(func() (map[string]string, error) { return takenApart(own) }))
	return j.text.Write(line)
}

func takenApart(line []byte) (map[string]string, error) {
	var whole map[string]any
	if err := json.Unmarshal(line, &whole); err != nil {
		return nil, fmt.Errorf("%s: %w", line, err)
	}
	read := map[string]string{}
	for name, value := range whole {
		read[name] = fmt.Sprint(value)
	}
	return read, nil
}

// lines gives those that have all of these.
func (j *journalOfTests) lines(t *testing.T, has map[string]string) (found []map[string]string) {
	t.Helper()
	j.mu.Lock()
	all := j.read
	j.mu.Unlock()
	for _, one := range all {
		read, err := one()
		if err != nil {
			t.Fatal(err)
		}
		matches := true
		for name, value := range has {
			matches = matches && read[name] == value
		}
		if matches {
			found = append(found, read)
		}
	}
	return found
}

func TestMain(m *testing.M) {
	slog.SetDefault(slog.New(slog.NewJSONHandler(&logged, nil)))
	// Whoever reads the environment sends a call there. Go reads it only once.
	proxy := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { proxied.Store(true) }))
	if err := os.Setenv("HTTP_PROXY", proxy.URL); err != nil {
		panic(err)
	}
	known.serve()
	ended := m.Run()
	proxy.Close()
	logged.mu.Lock()
	if text := logged.text.String(); strings.Contains(text, private) {
		fmt.Println("the log says what a call has said:", text)
		ended = 1
	}
	os.Exit(ended)
}

// logic finds books, and gives one or does what its number says.
type logic struct {
	booksv1.UnimplementedBooksServiceHandler
}

func (l logic) books(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, l) }

func (logic) FindBooks(_ context.Context, request *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	var found []*booksv1.Book
	for author, genre := range map[string]booksv1.Genre{
		"Bram Stoker": booksv1.Genre_GENRE_NOVEL, "William Blake": booksv1.Genre_GENRE_POETRY,
	} {
		if !request.HasGenre() || request.GetGenre() == genre {
			found = append(found, booksv1.Book_builder{
				Id: proto.String("a-book"), Title: proto.String("A title"), Author: &author, Genre: &genre, Copies: proto.Int32(1),
			}.Build())
		}
	}
	return booksv1.FindBooksResponse_builder{Books: found}.Build(), nil
}

func (logic) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	id, title := request.GetId(), "A title"
	info := &errdetails.ErrorInfo{Reason: "BOOK_NOT_FOUND", Metadata: map[string]string{"shelf": "3"}}
	switch id {
	case "panic":
		panic("cannot read " + private)
	case "index":
		title = strings.Split(private, "@")[len(title)]
	case "nothing":
		return nil, nil
	case "no-title":
		title = ""
	case "not-declared":
		return nil, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(connect.NewError(connect.CodeNotFound, private))
	case "of-others":
		info.Domain = "library.other.v1.OtherService"
		return nil, detailed(info)
	case "of-itself":
		info.Reason, info.Domain = "NOBODY_READS", "library.books.v1.BooksService"
		return nil, detailed(info)
	case "of-nobody":
		// As a function of an extension gives it.
		return nil, detailed(info)
	case "no-name":
		return nil, connect.NewError(connect.CodePermissionDenied, "Not today.")
	case "wrapped":
		return nil, fmt.Errorf("%s: %w", private, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(
			connect.NewError(connect.CodeNotFound, "Gone.")))
	case "none":
		// It is no error, and Go takes it for one because it has a type.
		var none *connect.Error
		return nil, none
	case "none-of-others":
		var none *os.PathError
		return nil, none
	case "two":
		return nil, errors.Join(errors.New(private), &os.PathError{Err: io.ErrClosedPipe})
	case "no-utf8":
		title = "Dracula \xff"
	case "own-time":
		return nil, fmt.Errorf("%s: %w", private, context.DeadlineExceeded)
	case "plain":
		return nil, fmt.Errorf("%s: %w", private, io.ErrUnexpectedEOF)
	case "nowhere":
		return nil, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(connect.NewError(connect.CodeNotFound, private))
	case "strange":
		// As a program answers whose sign-in does not take the token.
		info, _ := connect.CallInfoForServerContext(ctx)
		info.ResponseHeader().Set("WWW-Authenticate", `Bearer realm="inside"`)
		return nil, connect.NewError(connect.CodeUnauthenticated, private)
	case "gone":
		return nil, connect.NewError(connect.CodeUnavailable, private)
	case "late":
		return nil, connect.NewError(connect.CodeDeadlineExceeded, private)
	}
	book := booksv1.Book_builder{
		Id: &id, Title: &title, Author: proto.String("Somebody"), Copies: proto.Int32(0), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
	}.Build()
	if title == "" {
		book.ClearTitle()
	}
	return booksv1.GetBookResponse_builder{Book: book}.Build(), nil
}

func detailed(info *errdetails.ErrorInfo) error {
	named, err := connectproto.NewErrorDetail(info)
	more, other := connectproto.NewErrorDetail(&errdetails.RetryInfo{})
	return errors.Join(err, other, connect.NewError(connect.CodeNotFound, "Gone.").WithDetail(more).WithDetail(named))
}

// asks asks a neighbour for each book. An error goes on as it came, or gets a name of the own contract
// when the number begins with `named-`.
type asks struct {
	booksv1.UnimplementedBooksServiceHandler
	books booksv1.BooksServiceClient
}

func (a asks) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, a) }

func (a asks) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	id, named := strings.CutPrefix(request.GetId(), "named-")
	answer, err := a.books.GetBook(ctx, wanted(id))
	if err != nil && named {
		return nil, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(err)
	}
	return answer, err
}

func wanted(id string) *booksv1.GetBookRequest {
	return booksv1.GetBookRequest_builder{Id: &id}.Build()
}

func wantedCopy(id string) *booksv1.TakeCopyRequest {
	return booksv1.TakeCopyRequest_builder{Id: &id}.Build()
}

// open gives the address of a program that has these components open.
func open(t *testing.T, program *unisono.Program, components ...*unisono.Component) string {
	t.Helper()
	routes, err := program.Open(components...)
	if err != nil {
		t.Fatal(err)
	}
	return serve(t, routes)
}

func serve(t *testing.T, handler http.Handler) string {
	t.Helper()
	server := httptest.NewUnstartedServer(handler)
	// gRPC needs HTTP/2.
	server.Config.Protocols = &http.Protocols{}
	server.Config.Protocols.SetHTTP1(true)
	server.Config.Protocols.SetUnencryptedHTTP2(true)
	server.Start()
	t.Cleanup(server.Close)
	return server.URL
}

// everyProtocol gives a client of the program for each.
func everyProtocol(t *testing.T, address string) map[string]*connect.Client {
	t.Helper()
	http1, http2 := &http.Transport{}, &http.Transport{Protocols: &http.Protocols{}}
	http2.Protocols.SetUnencryptedHTTP2(true)
	t.Cleanup(http1.CloseIdleConnections)
	t.Cleanup(http2.CloseIdleConnections)
	older, newer := &http.Client{Transport: http1}, &http.Client{Transport: http2}
	return map[string]*connect.Client{
		"Connect":            connect.NewClient(connecthttp.NewTransport(older, address)),
		"Connect with JSON":  connect.NewClient(connecthttp.NewTransport(older, address, connecthttp.WithProtoJSON())),
		"Connect with GET":   connect.NewClient(connecthttp.NewTransport(older, address, connecthttp.WithHTTPGet())),
		"gRPC":               connect.NewClient(connecthttp.NewTransport(newer, address, connecthttp.WithGRPC())),
		"gRPC-Web":           connect.NewClient(connecthttp.NewTransport(older, address, connecthttp.WithGRPCWeb())),
		"MCP":                connect.NewClient(connectmcp.NewTransport(older, address+"/mcp")),
		"Connect over HTTP2": connect.NewClient(connecthttp.NewTransport(newer, address)),
	}
}

// elsewhere has the ways to a component in another program.
var elsewhere = map[string][]unisono.Way{
	"over Connect": nil, "over HTTP/1.1": {unisono.OverHTTP1()}, "over HTTP/2": {unisono.OverHTTP2()}, "over gRPC": {unisono.OverGRPC()},
	"over MCP": {unisono.OverMCP("/mcp")}, "over MCP and HTTP/2": {unisono.OverHTTP2(), unisono.OverMCP("/mcp")},
}

// everyWay gives the ways of a program to a component: in its own memory, and in another program.
func everyWay(t *testing.T, program *unisono.Program, there *unisono.Component) map[string]*connect.Client {
	t.Helper()
	address := open(t, program, there)
	every := map[string]*connect.Client{"through memory": program.Nearby(there)}
	for name, ways := range elsewhere {
		// Behind a gateway the address may have an end of its own.
		client, err := program.At(address+"/", ways...)
		if err != nil {
			t.Fatal(err)
		}
		every[name] = client
	}
	return every
}

// Else a program would get a way that it has not asked for.
func TestTwoWaysThatAreNotThereAtOnceAreRefused(t *testing.T) {
	t.Parallel()
	program := library(t)
	http1, http2, grpc := unisono.OverHTTP1(), unisono.OverHTTP2(), unisono.OverGRPC()
	mcp, compressed := unisono.OverMCP("/mcp"), unisono.CompressedAnswers()
	for _, one := range []struct {
		ways         []unisono.Way
		first, other string
	}{
		{[]unisono.Way{http1, http2}, "OverHTTP1", "OverHTTP2"},
		{[]unisono.Way{http2, http1}, "OverHTTP2", "OverHTTP1"},
		{[]unisono.Way{http1, grpc}, "OverHTTP1", "OverGRPC"},
		{[]unisono.Way{grpc, http2}, "OverGRPC", "OverHTTP2"},
		{[]unisono.Way{grpc, mcp}, "OverMCP", "OverGRPC"},
		{[]unisono.Way{mcp, grpc}, "OverMCP", "OverGRPC"},
		{[]unisono.Way{mcp, compressed}, "OverMCP", "CompressedAnswers"},
		{[]unisono.Way{compressed, http1, mcp}, "OverMCP", "CompressedAnswers"},
	} {
		_, err := program.At("http://books.test", one.ways...)
		refused(t, err, one.first+" and "+one.other+" do not go together: take one of them away")
	}
	for _, ways := range [][]unisono.Way{{http1, http1}, {http1, mcp}, {http2, mcp}, {grpc, compressed}, {http1, compressed}} {
		if _, err := program.At("http://books.test", ways...); err != nil {
			t.Error(err)
		}
	}
}

// What a program chooses is what goes to the neighbour, and nobody agrees on something else.
func TestANeighbourIsCalledAsTheProgramChooses(t *testing.T) {
	t.Parallel()
	came := make(chan string, 1)
	address := serve(t, http.HandlerFunc(func(answer http.ResponseWriter, request *http.Request) {
		came <- request.Proto + " " + request.Header.Get("Content-Type")
		answer.WriteHeader(http.StatusServiceUnavailable)
	}))
	program := library(t)
	for way, expected := range map[string]string{
		"over Connect": "HTTP/1.1 application/proto", "over HTTP/1.1": "HTTP/1.1 application/proto",
		"over HTTP/2": "HTTP/2.0 application/proto", "over gRPC": "HTTP/2.0 application/grpc",
		"over MCP": "HTTP/1.1 application/json", "over MCP and HTTP/2": "HTTP/2.0 application/json",
	} {
		client, err := program.At(address, elsewhere[way]...)
		if err != nil {
			t.Fatal(err)
		}
		if err := asked(t.Context(), client, getBook, "a-book"); connect.CodeOf(err) != connect.CodeUnavailable {
			t.Errorf("%s: %v", way, err)
		}
		if said := <-came; said != expected {
			t.Errorf("%s: %s", way, said)
		}
	}
}

// desk lends the books, as that of the example does, but to anybody.
type desk struct {
	loansv1.UnimplementedLoansServiceHandler
	copies booksv1.CopiesServiceClient
}

func (d desk) component(server *connect.Server) { loansv1.RegisterLoansServiceHandler(server, d) }

func (d desk) LendBook(ctx context.Context, request *loansv1.LendBookRequest) (*loansv1.LendBookResponse, error) {
	taken, err := d.copies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: proto.String(request.GetBookId())}.Build())
	switch booksv1.CopiesServiceTakeCopyProblemOf(err) {
	case booksv1.CopiesServiceTakeCopyProblem_BOOK_NOT_FOUND, booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT:
		return nil, loansv1.LoansServiceLendBookProblem_BOOK_NOT_THERE.With(
			connect.NewError(connect.CodeFailedPrecondition, "The library does not have this book now."))
	}
	if err != nil {
		return nil, err
	}
	return loansv1.LendBookResponse_builder{Loan: loansv1.Loan_builder{
		BookId: proto.String(taken.GetBook().GetId()),
		Title:  proto.String(taken.GetBook().GetTitle()),
		Due:    timestamppb.New(time.Now().AddDate(0, 0, 14)),
	}.Build()}.Build(), nil
}

// standIn takes the place of the books in a test of the desk. It needs nothing but the contract.
type standIn struct {
	booksv1.UnimplementedCopiesServiceHandler
}

func (standIn) TakeCopy(_ context.Context, request *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	gone := connect.NewError(connect.CodeNotFound, "It is gone.")
	book := booksv1.Book_builder{
		Id: proto.String("dracula"), Title: proto.String("Dracula"), Author: proto.String("Bram Stoker"),
		Copies: proto.Int32(1), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
	}.Build()
	switch request.GetId() {
	case "dracula":
	case "not-declared":
		return nil, booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(gone)
	case "no-title":
		book.ClearTitle()
	default:
		return nil, booksv1.CopiesServiceTakeCopyProblem_BOOK_NOT_FOUND.With(gone)
	}
	return booksv1.TakeCopyResponse_builder{Book: book}.Build(), nil
}

func (s standIn) component(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, s) }

// The logic does not know where its neighbour is, and whoever calls does not see it.
func TestAComponentCallsAnotherWhereverItIs(t *testing.T) {
	t.Parallel()
	program := library(t)
	ways := everyWay(t, program, component(t, program, standIn{}.component))
	for way, neighbour := range ways {
		address := open(t, program, component(t, program, desk{copies: booksv1.NewCopiesServiceClient(neighbour)}.component))
		for protocol, client := range everyProtocol(t, address) {
			loans := loansv1.NewLoansServiceClient(client)
			lend := func(id string) (*loansv1.LendBookResponse, error) {
				return loans.LendBook(t.Context(), loansv1.LendBookRequest_builder{BookId: &id}.Build())
			}
			lent, err := lend("dracula")
			if err != nil || lent.GetLoan().GetTitle() != "Dracula" {
				t.Errorf("%s, %s: %v, %v", way, protocol, lent, err)
			}
			_, err = lend("no-such-book")
			if connect.CodeOf(err) != connect.CodeFailedPrecondition ||
				loansv1.LoansServiceLendBookProblemOf(err) != loansv1.LoansServiceLendBookProblem_BOOK_NOT_THERE {
				t.Errorf("%s, %s: %v", way, protocol, err)
			}
		}
	}
}

// So a test does not pass with what the contract forbids to the neighbour.
func TestAStandInIsHeldToTheContract(t *testing.T) {
	t.Parallel()
	program := library(t)
	there := program.Nearby(component(t, program, standIn{}.component))
	copies := booksv1.NewCopiesServiceClient(there)
	for _, id := range []string{"not-declared", "no-title"} {
		_, err := copies.TakeCopy(t.Context(), booksv1.TakeCopyRequest_builder{Id: &id}.Build())
		if connect.CodeOf(err) != connect.CodeInternal {
			t.Errorf("%s: %v", id, err)
		}
	}
	// Of what it does not have the test hears nothing else.
	_, err := booksv1.NewBooksServiceClient(there).GetBook(t.Context(), wanted("dracula"))
	if connect.CodeOf(err) != connect.CodeUnimplemented {
		t.Error(err)
	}
}

func TestWhatTheLogicSaysGoesOutAsItsContractHasIt(t *testing.T) {
	t.Parallel()
	program := library(t)
	address := open(t, program, component(t, program, logic{}.books))
	clients := everyProtocol(t, address)
	clients["through memory"] = program.Nearby(component(t, program, logic{}.books))
	named := booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND
	for protocol, client := range clients {
		reader := booksv1.NewBooksServiceClient(client)
		for id, expected := range map[string]struct {
			code connect.Code
			text string
			name booksv1.BooksServiceGetBookProblem
		}{
			"panic":          {connect.CodeInternal, "The method broke.", ""},
			"index":          {connect.CodeInternal, "The method broke.", ""},
			"nothing":        {connect.CodeInternal, "The answer breaks the contract.", ""},
			"no-title":       {connect.CodeInternal, "The answer breaks the contract.", ""},
			"not-declared":   {connect.CodeInternal, "The method failed in a way that its contract does not name.", ""},
			"of-others":      {connect.CodeInternal, "The method failed in a way that its contract does not name.", ""},
			"of-itself":      {connect.CodeInternal, "The method failed in a way that its contract does not name.", ""},
			"of-nobody":      {connect.CodeNotFound, "Gone.", named},
			"wrapped":        {connect.CodeNotFound, "Gone.", named},
			"no-name":        {connect.CodePermissionDenied, "Not today.", ""},
			"plain":          {connect.CodeUnknown, "", ""},
			"two":            {connect.CodeUnknown, "", ""},
			"own-time":       {connect.CodeDeadlineExceeded, "", ""},
			"none":           {connect.CodeUnknown, "", ""},
			"none-of-others": {connect.CodeInternal, "The method broke.", ""},
			"no-utf8":        {connect.CodeInternal, "The answer breaks the contract.", ""},
		} {
			_, err := reader.GetBook(t.Context(), wanted(id))
			told := asError(t, err)
			if told.Code() != expected.code || told.Message() != expected.text ||
				booksv1.BooksServiceGetBookProblemOf(err) != expected.name {
				t.Errorf("%s, %s: %v, %v", protocol, id, told, told.Details())
			}
			if strings.Contains(fmt.Sprint(err, told.Details()), private) {
				t.Errorf("%s, %s: it says what nobody may read: %v", protocol, id, err)
			}
			if id != "of-nobody" {
				continue
			}
			// It has become an error of the method, and nothing of it is lost.
			details := told.Details()
			info, err := connectproto.UnmarshalErrorDetail(details[len(details)-1])
			if err != nil || len(details) != 2 || !proto.Equal(info, &errdetails.ErrorInfo{
				Reason: "BOOK_NOT_FOUND", Domain: "library.books.v1.BooksService", Metadata: map[string]string{"shelf": "3"},
			}) {
				t.Errorf("%s: %v, %v", protocol, info, err)
			}
		}
		if good, err := reader.GetBook(t.Context(), wanted("good")); err != nil || good.GetBook().GetTitle() != "A title" {
			t.Errorf("%s: after all that: %v, %v", protocol, good, err)
		}
	}
	const says, nothing = "an answer breaks the contract", "the logic gave an error that tells whoever calls nothing"
	for _, what := range []map[string]string{
		{"msg": says, "part": "unisono/limits", "why": "book.title: required"},
		{"msg": says, "part": "unisono/limits", "why": "book.title: no UTF-8"},
		{"msg": "the contract does not declare this problem", "part": "unisono/problem", "name": "NO_COPY_LEFT", "of": "library.books.v1.CopiesService"},
		{"msg": nothing, "part": "unisono/problem", "types": "*fmt.wrapError, *errors.errorString"},
		{"msg": nothing, "part": "unisono/problem", "types": "*errors.joinError, *errors.errorString, *fs.PathError, *errors.errorString"},
	} {
		has := map[string]string{"level": "ERROR", "method": getBook}
		maps.Copy(has, what)
		if len(logged.lines(t, has)) == 0 {
			t.Errorf("the log does not say %v", has)
		}
	}
}

// Of what broke the log has the place alone. A panic often quotes the value that the code stumbled over.
func TestTheLogSaysWhereTheCodeBroke(t *testing.T) {
	t.Parallel()
	program := library(t)
	var broken []int
	reader := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, brittle{lines: &broken}.component)))
	for _, id := range []string{"panic", "index", "again", "nobody"} {
		if _, err := reader.GetBook(t.Context(), wanted(id)); connect.CodeOf(err) != connect.CodeInternal {
			t.Errorf("%s: %v", id, err)
		}
	}
	if len(broken) != 4 {
		t.Fatalf("it broke at %v", broken)
	}
	for _, line := range broken {
		place := fmt.Sprintf("program_test.go:%d", line)
		found := false
		for _, one := range logged.lines(t, map[string]string{"part": "unisono/panic", "method": getBook}) {
			found = found || strings.HasSuffix(one["place"], place)
		}
		if !found {
			t.Errorf("the log does not name %s", place)
		}
	}
}

// brittle breaks, and notes in which line.
type brittle struct {
	booksv1.UnimplementedBooksServiceHandler
	lines *[]int
}

func (b brittle) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, b) }

func (b brittle) GetBook(_ context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	next := func() {
		_, _, line, _ := runtime.Caller(1)
		*b.lines = append(*b.lines, line+1)
	}
	var nobodyHere *journalOfTests
	switch request.GetId() {
	case "panic":
		next()
		panic(private)
	case "again":
		// As a transaction does that has to be undone.
		defer func() { panic(recover()) }()
		next()
		panic(private)
	case "index":
		next()
		_ = strings.Split(private, "@")[len(private)]
	default:
		next()
		nobodyHere.text.Reset()
	}
	return nil, nil
}

// What a neighbour says is meant for whoever called it, and that is the logic here.
func TestAnErrorOfANeighbourGoesNoFurtherWithItsWords(t *testing.T) {
	t.Parallel()
	program := library(t)
	for way, neighbour := range everyWay(t, program, component(t, program, logic{}.books)) {
		asking := component(t, program, asks{books: booksv1.NewBooksServiceClient(neighbour)}.component)
		for protocol, client := range everyProtocol(t, open(t, program, asking)) {
			reader := booksv1.NewBooksServiceClient(client)
			for id, expected := range map[string]struct {
				code connect.Code
				text string
			}{
				"strange":       {connect.CodeInternal, "Something that the method needs failed."},
				"nowhere":       {connect.CodeInternal, "Something that the method needs failed."},
				"no-title":      {connect.CodeInternal, "Something that the method needs failed."},
				"plain":         {connect.CodeInternal, "Something that the method needs failed."},
				"gone":          {connect.CodeUnavailable, "Something that the method needs does not answer."},
				"late":          {connect.CodeDeadlineExceeded, "Something that the method needs took too long."},
				"named-nowhere": {connect.CodeNotFound, private},
				"named-strange": {connect.CodeUnauthenticated, private},
			} {
				ctx, info := connect.NewClientContext(t.Context())
				_, err := reader.GetBook(ctx, wanted(id))
				told := asError(t, err)
				if told.Code() != expected.code || told.Message() != expected.text {
					t.Errorf("%s, %s, %s: %v", way, protocol, id, told)
				}
				if where := info.ResponseHeader().Get("WWW-Authenticate"); where != "" {
					t.Errorf("%s, %s, %s: it says where to sign in: %s", way, protocol, id, where)
				}
				name, details := booksv1.BooksServiceGetBookProblemOf(err), len(told.Details())
				if strings.HasPrefix(id, "named-") != (name != "" && details == 1) || (name == "" && details != 0) {
					t.Errorf("%s, %s, %s: %v", way, protocol, id, told.Details())
				}
			}
			if _, err := reader.GetBook(t.Context(), wanted("good")); err != nil {
				t.Errorf("the control: %s, %s: %v", way, protocol, err)
			}
		}
	}
	has := map[string]string{
		"level": "ERROR", "part": "unisono/problem", "msg": "the logic gave on an error of a neighbour",
		"method": getBook, "code": "not_found", "name": "BOOK_NOT_FOUND",
	}
	if len(logged.lines(t, has)) == 0 {
		t.Errorf("the log does not say %v", has)
	}
}

func TestANeighbourThatIsNotThereIsUnavailable(t *testing.T) {
	t.Parallel()
	program := library(t)
	gone := httptest.NewServer(http.NotFoundHandler())
	gone.Close()
	for _, ways := range [][]unisono.Way{nil, {unisono.OverMCP("/mcp")}} {
		neighbour, err := program.At(gone.URL, ways...)
		if err != nil {
			t.Fatal(err)
		}
		asking := component(t, program, asks{books: booksv1.NewBooksServiceClient(neighbour)}.component)
		_, err = booksv1.NewBooksServiceClient(program.Nearby(asking)).GetBook(t.Context(), wanted("good"))
		if told := asError(t, err); told.Code() != connect.CodeUnavailable ||
			told.Message() != "Something that the method needs does not answer." {
			t.Errorf("%d: %v", len(ways), told)
		}
	}
	// Whoever runs the program has to know why: nobody is there, or its name or its certificate is wrong.
	told := 0
	for _, line := range logged.lines(t, map[string]string{"msg": "the logic gave on an error of a neighbour", "code": "unavailable"}) {
		if strings.Contains(line["why"], strings.TrimPrefix(gone.URL, "http://")) {
			told++
		}
	}
	if told != 2 {
		t.Errorf("the log says %d times why", told)
	}
}

// sees tells what of a call came to it.
type sees struct {
	booksv1.UnimplementedBooksServiceHandler
	come chan context.Context
	wait bool
}

func (s sees) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, s) }

func (s sees) GetBook(ctx context.Context, _ *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	s.come <- ctx
	if s.wait {
		<-ctx.Done()
		return nil, ctx.Err()
	}
	return logic{}.GetBook(ctx, wanted("good"))
}

// Over the network the client could not even send it.
func TestNothingButTextComesToANeighbourInMemory(t *testing.T) {
	t.Parallel()
	program := library(t)
	come := make(chan context.Context, 10)
	there := component(t, program, sees{come: come}.component)
	overConnect, err := program.At(open(t, program, there))
	if err != nil {
		t.Fatal(err)
	}
	for way, neighbour := range map[string]*connect.Client{"through memory": program.Nearby(there), "over Connect": overConnect} {
		_, err := booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("dracula\xff"))
		if connect.CodeOf(err) != connect.CodeInternal || !strings.Contains(err.Error(), "UTF-8") || len(come) != 0 {
			t.Errorf("%s: %v", way, err)
		}
	}
}

type keyOfTheCaller struct{}

// It would learn otherwise who calls, past the sign-in, and only when it is in the same program.
func TestANeighbourInMemoryGetsNothingButTheTimeAndTheEndOfACall(t *testing.T) {
	t.Parallel()
	program := library(t)
	come := make(chan context.Context, 1)
	reader := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, sees{come: come}.component)))
	known := context.WithValue(t.Context(), keyOfTheCaller{}, private)
	limited, cancel := context.WithTimeout(known, time.Minute)
	defer cancel()
	limited, info := connect.NewClientContext(limited)
	info.RequestHeader().Set("Accept-Language", "en")
	if _, err := reader.GetBook(limited, wanted("good")); err != nil {
		t.Fatal(err)
	}
	seen := <-come
	if value := seen.Value(keyOfTheCaller{}); value != nil {
		t.Errorf("it learns %v", value)
	}
	until, _ := limited.Deadline()
	if there, has := seen.Deadline(); !has || !there.Equal(until) {
		t.Errorf("the time is %v and not %v", there, until)
	}
	// What a header says goes along, as it does over the network.
	if there, has := connect.CallInfoForServerContext(seen); !has || there.RequestHeader().Get("Accept-Language") != "en" ||
		there.Spec.Procedure != getBook {
		t.Errorf("the headers are lost: %v", there)
	}
	if seen.Err() == nil {
		t.Error("the call is over, and its context is not")
	}

	waiting := booksv1.NewBooksServiceClient(program.Nearby(component(t, program, sees{come: come, wait: true}.component)))
	ctx, hangUp := context.WithCancel(known)
	ended := make(chan error)
	go func() {
		_, err := waiting.GetBook(ctx, wanted("good"))
		ended <- err
	}()
	seen = <-come
	hangUp()
	if err := <-ended; connect.CodeOf(err) != connect.CodeCanceled {
		t.Error(err)
	}
	select {
	case <-seen.Done():
	case <-time.After(5 * time.Second):
		t.Error("the neighbour does not hear that its caller has hung up")
	}
}

// late ends when nobody waits for it any more, and then says how.
type late struct {
	booksv1.UnimplementedBooksServiceHandler
	come  chan struct{}
	books booksv1.BooksServiceClient
	ended chan struct{}
}

func (l late) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, l) }

func (l late) FindBooks(ctx context.Context, request *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	defer func() { l.ended <- struct{}{} }()
	l.come <- struct{}{}
	switch request.GetTitle() {
	case "asks":
		_, err := l.books.GetBook(ctx, wanted("good"))
		return nil, err
	case "itself":
		<-ctx.Done()
		return nil, ctx.Err()
	default:
		<-ctx.Done()
		return nil, &os.PathError{Err: errors.New(private)}
	}
}

func TestTheLogSaysOfACallThatIsOverOnlyWhatHasFailed(t *testing.T) {
	t.Parallel()
	program := library(t)
	never := make(chan context.Context, 10)
	slow := program.Nearby(component(t, program, sees{come: never, wait: true}.component))
	logic := late{come: make(chan struct{}, 1), books: booksv1.NewBooksServiceClient(slow), ended: make(chan struct{}, 1)}
	there := component(t, program, logic.component)
	reader := booksv1.NewBooksServiceClient(program.Nearby(there))
	const findBooks = "/library.books.v1.BooksService/FindBooks"
	lines := func() int { return len(logged.lines(t, map[string]string{"method": findBooks})) }
	// saysOf gives how many lines there are of a call whose caller hangs up, and does not wait for more than are expected.
	saysOf := func(how string, expected int) int {
		before := lines()
		ctx, hangUp := context.WithCancel(t.Context())
		go func() {
			<-logic.come
			hangUp()
		}()
		_, err := reader.FindBooks(ctx, booksv1.FindBooksRequest_builder{Title: &how}.Build())
		if connect.CodeOf(err) != connect.CodeCanceled {
			t.Errorf("%s: %v", how, err)
		}
		<-logic.ended
		// The line comes a moment after the end of the logic, on a busy machine a long one.
		for wait := 0; lines()-before < expected && wait < 200; wait++ {
			time.Sleep(10 * time.Millisecond)
		}
		time.Sleep(50 * time.Millisecond)
		return lines() - before
	}
	for how, expected := range map[string]int{"asks": 0, "itself": 0, "fails": 1} {
		more := saysOf(how, expected)
		// On a busy machine work may go on for a while after its time, which the log says too: not each time.
		for again := 0; more != expected && again < 4; again++ {
			more = saysOf(how, expected)
		}
		if more != expected {
			t.Errorf("%s: the log has %d lines of it", how, more)
		}
	}
	// Whoever still listens hears why it ended.
	for how, answer := range map[string]string{
		"asks":   `504 application/json {"code":"deadline_exceeded","message":"The call took too long."}`,
		"itself": `504 application/json {"code":"deadline_exceeded","message":"The call took too long."}`,
	} {
		address := open(t, program, there)
		patiently(t, func(waits time.Duration) bool {
			request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+findBooks, strings.NewReader(`{"title":"`+how+`"}`))
			if err != nil {
				t.Fatal(err)
			}
			request.Header.Set("Content-Type", "application/json")
			request.Header.Set("Connect-Timeout-Ms", strconv.FormatInt(waits.Milliseconds(), 10))
			if told := answerTo(t, request); told != answer {
				t.Errorf("%s: %s", how, told)
			}
			select {
			case <-logic.come:
				_ = soon(t, "the end", logic.ended)
				return true
			case <-time.After(time.Second):
				return false
			}
		})
	}
}

func TestWhatIsNotThereIsRefusedInTheWayOfTheProtocol(t *testing.T) {
	t.Parallel()
	program := library(t)
	routes, err := program.Open(component(t, program, logic{}.books))
	if err != nil {
		t.Fatal(err)
	}
	routes.HandleFunc("GET /health/live", func(w http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(w, "UP") })
	address := serve(t, routes)
	for protocol, client := range everyProtocol(t, address) {
		// The one is closed, and of the other nobody knows anything.
		id := "dracula"
		_, closed := booksv1.NewCopiesServiceClient(client).TakeCopy(t.Context(), booksv1.TakeCopyRequest_builder{Id: &id}.Build())
		unknown := client.CallUnary(t.Context(), connect.Spec{Procedure: "/library.other.v1.OtherService/Ask"}, wanted(id), wanted(id))
		none := client.CallUnary(t.Context(), connect.Spec{Procedure: "/library.books.v1.BooksService/NoSuch"}, wanted(id), wanted(id))
		for what, err := range map[string]error{"closed": closed, "unknown": unknown, "no method": none} {
			if connect.CodeOf(err) != connect.CodeUnimplemented {
				t.Errorf("%s, %s: %v", protocol, what, err)
			}
		}
	}
	for path, expected := range map[string]string{
		"/library.books.v1.CopiesService/TakeCopy": `404 application/json {"code":"unimplemented","message":"There is no such method."}`,
		"/library.books.v1.BooksService/NoSuch":    `404 application/json {"code":"unimplemented","message":"There is no such method."}`,
		"/health/live":                             "405 text/plain; charset=utf-8 Method Not Allowed",
	} {
		if answer := post(t, address+path, "application/json", `{}`); answer != expected {
			t.Errorf("%s: %s", path, answer)
		}
	}
}

// Read as a field that is not there, it would be a question for all books.
func TestANameThatAnEnumDoesNotHaveIsNotPassedOver(t *testing.T) {
	t.Parallel()
	program := library(t)
	address := open(t, program, component(t, program, logic{}.books)) + "/library.books.v1.BooksService/FindBooks"
	for how, ask := range map[string]func(message string) (*http.Request, error){
		"POST": func(message string) (*http.Request, error) {
			return http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(message))
		},
		"GET": func(message string) (*http.Request, error) {
			query := url.Values{"connect": {"v1"}, "encoding": {"json"}, "message": {message}}
			return http.NewRequestWithContext(t.Context(), http.MethodGet, address+"?"+query.Encode(), http.NoBody)
		},
		"gRPC-Web": func(message string) (*http.Request, error) {
			framed := string([]byte{0, 0, 0, 0, byte(len(message))}) + message
			return http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(framed))
		},
	} {
		said := func(message string) string {
			request, err := ask(message)
			if err != nil {
				t.Fatal(err)
			}
			request.Header.Set("Content-Type", map[string]string{"POST": "application/json", "gRPC-Web": "application/grpc-web+json"}[how])
			answer, err := http.DefaultClient.Do(request)
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = answer.Body.Close() }()
			text, err := io.ReadAll(answer.Body)
			if err != nil {
				t.Fatal(err)
			}
			// An error of gRPC-Web stands in the head.
			return answer.Header.Get("Grpc-Message") + string(text)
		}
		if refused := said(`{"genre":"GENRE_OTHER"}`); !strings.Contains(refused, "GENRE_OTHER") {
			t.Errorf("%s: %s", how, refused)
		}
		// A newer program may say more than this one knows.
		if found := said(`{"genre":"GENRE_POETRY","shelf":"7"}`); strings.Count(found, "GENRE_") != 1 || !strings.Contains(found, "Blake") {
			t.Errorf("%s: %s", how, found)
		}
	}
}

// The ServeMux takes no two patterns of which each fits something that the other does not.
func TestAnApplicationMayTakeAllOtherAddresses(t *testing.T) {
	t.Parallel()
	program := library(t)
	routes, err := program.Open(component(t, program, logic{}.books))
	if err != nil {
		t.Fatal(err)
	}
	pages := func(w http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(w, "a page") }
	for _, pattern := range []string{"/", "GET /", "GET /{page}", "GET /loans/{loan}", "GET /static/"} {
		routes.HandleFunc(pattern, pages)
	}
	address := serve(t, routes)
	if answer := post(t, address+"/loans/of/anna", "text/plain", ""); answer != "200 text/plain; charset=utf-8 a page" {
		t.Error(answer)
	}
	for protocol, client := range everyProtocol(t, address) {
		if _, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("dracula")); err != nil {
			t.Errorf("%s: %v", protocol, err)
		}
		// None of them is a page.
		_, err := booksv1.NewCopiesServiceClient(client).TakeCopy(t.Context(), booksv1.TakeCopyRequest_builder{Id: proto.String("dracula")}.Build())
		if connect.CodeOf(err) != connect.CodeUnimplemented {
			t.Errorf("%s: %v", protocol, err)
		}
	}
	// An agent asks whether the program says something by itself, and takes no page for an answer.
	request, err := http.NewRequestWithContext(t.Context(), http.MethodGet, address+"/mcp", nil)
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Accept", "text/event-stream")
	if answer := answerTo(t, request); !strings.HasPrefix(answer, "405 ") {
		t.Error(answer)
	}
}

// The system says which certificates are good, and it knows nothing of this one.
func TestANeighbourWhoseCertificateNobodyKnowsIsNotCalled(t *testing.T) {
	t.Parallel()
	called := make(chan struct{}, 2)
	stranger := httptest.NewUnstartedServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { called <- struct{}{} }))
	stranger.Config.ErrorLog = log.New(io.Discard, "", 0)
	stranger.StartTLS()
	t.Cleanup(stranger.Close)
	program := library(t)
	for name, ways := range map[string][]unisono.Way{"Connect": nil, "MCP": {unisono.OverMCP("/mcp")}} {
		client, err := program.At(stranger.URL, ways...)
		if err != nil {
			t.Fatal(err)
		}
		_, err = booksv1.NewBooksServiceClient(client).GetBook(t.Context(), wanted("good"))
		if certificate := (*tls.CertificateVerificationError)(nil); connect.CodeOf(err) != connect.CodeUnavailable || !errors.As(err, &certificate) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if len(called) > 0 {
		t.Error("it was called")
	}
}

// That of Go lets go of all but two connections as soon as nobody needs them, and makes the next call wait
// for a new one.
func TestTheConnectionsToANeighbourStay(t *testing.T) {
	t.Parallel()
	const atOnce = 10
	made := 0
	// net/http closes one itself when it hears 50 milliseconds after the answer that the request is out, which happens on
	// a busy machine, once in thousands of calls. With the two that stay as Go has it there are 26 each time.
	for range 3 {
		if made = connectionsFor(t, atOnce); made == atOnce {
			return
		}
	}
	t.Errorf("%d connections", made)
}

// connectionsFor tells how many connections so many calls at once make, which come three times.
func connectionsFor(t *testing.T, atOnce int) int {
	t.Helper()
	program := library(t)
	routes, err := program.Open(component(t, program, meets{come: &atomic.Int32{}, all: int32(atOnce)}.component))
	if err != nil {
		t.Fatal(err)
	}
	var connections atomic.Int32
	server := httptest.NewUnstartedServer(routes)
	server.Config.ConnState = func(_ net.Conn, state http.ConnState) {
		if state == http.StateNew {
			connections.Add(1)
		}
	}
	server.Start()
	t.Cleanup(server.Close)
	neighbour, err := program.At(server.URL)
	if err != nil {
		t.Fatal(err)
	}
	reader := booksv1.NewBooksServiceClient(neighbour)
	for range 3 {
		var calls sync.WaitGroup
		for range atOnce {
			calls.Go(func() {
				if _, err := reader.GetBook(t.Context(), wanted("good")); err != nil {
					t.Error(err)
				}
			})
		}
		calls.Wait()
		// The last answers are read, and their connections are not back yet.
		time.Sleep(20 * time.Millisecond)
	}
	return int(connections.Load())
}

// meets answers when so many have come as it waits for.
type meets struct {
	booksv1.UnimplementedBooksServiceHandler
	come *atomic.Int32
	all  int32
}

func (m meets) component(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, m) }

func (m meets) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	for all := (m.come.Add(1) + m.all - 1) / m.all * m.all; m.come.Load() < all; {
		time.Sleep(time.Millisecond)
	}
	return logic{}.GetBook(ctx, request)
}

// Its address may have more of its own than the name of a machine.
func TestANeighbourBehindAGateway(t *testing.T) {
	t.Parallel()
	program := library(t)
	routes, err := program.Open(component(t, program, logic{}.books))
	if err != nil {
		t.Fatal(err)
	}
	gateway := http.NewServeMux()
	gateway.Handle("/books/", http.StripPrefix("/books", routes))
	address := serve(t, gateway)
	for _, end := range []string{"/books", "/books/"} {
		for _, ways := range [][]unisono.Way{nil, {unisono.OverMCP("/mcp")}} {
			neighbour, err := program.At(address+end, ways...)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("dracula")); err != nil {
				t.Errorf("%s, %d: %v", end, len(ways), err)
			}
		}
	}
}

func TestMCPIsAnsweredWhereTheProgramSays(t *testing.T) {
	t.Parallel()
	program := library(t, unisono.WithMCPAt("/mcp/library"))
	address := open(t, program, component(t, program, logic{}.books))
	neighbour, err := program.At(address, unisono.OverMCP("/mcp/library"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("dracula")); err != nil {
		t.Error(err)
	}
	if answer := post(t, address+"/mcp", "application/json", `{}`); !strings.HasPrefix(answer, "404 ") {
		t.Errorf("it is at the usual address too: %s", answer)
	}
}

// Its variables are those of a person at the machine, and a neighbour is none of their affairs.
func TestNoProxyOfTheEnvironmentHearsOfACall(t *testing.T) {
	t.Parallel()
	program := library(t)
	for _, ways := range [][]unisono.Way{nil, {unisono.OverMCP("/mcp")}} {
		// Nothing is ever at this address, and Go asks no proxy for one of the machine itself.
		neighbour, err := program.At("http://192.0.2.1", ways...)
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(t.Context(), 100*time.Millisecond)
		_, err = booksv1.NewBooksServiceClient(neighbour).GetBook(ctx, wanted("dracula"))
		cancel()
		if err == nil || proxied.Load() {
			t.Errorf("%d: a proxy hears of it: %v", len(ways), err)
		}
	}
}

// The call would come to somebody whom the program does not name, with the token of whoever calls.
func TestANeighbourSendsNobodyElsewhere(t *testing.T) {
	t.Parallel()
	program := library(t)
	elsewhere := make(chan string, 10)
	there := serve(t, http.HandlerFunc(func(_ http.ResponseWriter, r *http.Request) { elsewhere <- r.URL.Path }))
	address := serve(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, there, http.StatusTemporaryRedirect)
	}))
	for _, ways := range [][]unisono.Way{nil, {unisono.OverMCP("/mcp")}} {
		neighbour, err := program.At(address, ways...)
		if err != nil {
			t.Fatal(err)
		}
		_, err = booksv1.NewBooksServiceClient(neighbour).GetBook(t.Context(), wanted("dracula"))
		if err == nil || len(elsewhere) != 0 {
			t.Errorf("%d: %v", len(ways), err)
		}
	}
}

// post asks as a person does who has only curl.
func post(t *testing.T, address, form, text string) string {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(text))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", form)
	request.Header.Set("Accept", "application/json, text/event-stream")
	return answerTo(t, request)
}

// answerTo gives the status, the form and the text of an answer.
func answerTo(t *testing.T, request *http.Request) string {
	t.Helper()
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = answer.Body.Close() }()
	body, err := io.ReadAll(answer.Body)
	if err != nil {
		t.Fatal(err)
	}
	return fmt.Sprintf("%d %s %s", answer.StatusCode, answer.Header.Get("Content-Type"), bytes.TrimSpace(body))
}

func asError(t *testing.T, err error) *connect.Error {
	t.Helper()
	var said *connect.Error
	if !errors.As(err, &said) {
		t.Fatalf("no error of Connect: %v", err)
	}
	return said
}
