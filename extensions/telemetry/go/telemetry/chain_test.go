package telemetry_test

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"maps"
	"net"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/propagation"
	"go.opentelemetry.io/otel/trace"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetry"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetrytest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

const (
	findBooks = "library.books.v1.BooksService/FindBooks"
	getBook   = "library.books.v1.BooksService/GetBook"
	takeCopy  = "library.books.v1.CopiesService/TakeCopy"

	// caller is the step of somebody else that calls the library.
	caller = "b7ad6b7169203331"

	// later is how long the logic has something to do when it has answered.
	later = 300 * time.Millisecond
)

// afterwards is what the logic still does when it has answered. Its line belongs to the log of its own test.
var afterwards sync.WaitGroup

// watched is a program whose steps and lines go to a collector. Its log takes only warnings, and the steps do not depend on
// that.
type watched struct {
	*telemetrytest.Collector

	sends *telemetry.Telemetry
	log   *text
}

// text is what the log has written.
type text struct {
	mu   sync.Mutex
	said strings.Builder
}

func (t *text) Write(part []byte) (int, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.said.Write(part)
}

func (t *text) String() string {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.said.String()
}

// watch lets the log of the test go there. A program has one log, so no other test may run beside.
func watch(t *testing.T, changes ...telemetry.Option) *watched {
	t.Helper()
	collector := telemetrytest.Start(t)
	return watchAt(t, collector, telemetry.Settings{Address: collector.Address, Name: "test", Version: "0.0.0"}, changes...)
}

func watchAt(t *testing.T, collector *telemetrytest.Collector, settings telemetry.Settings, changes ...telemetry.Option) *watched {
	t.Helper()
	sends, err := telemetry.Start(settings, changes...)
	if err != nil {
		t.Fatal(err)
	}
	seen, before := &watched{collector, sends, &text{}}, slog.Default()
	written := slog.NewTextHandler(seen.log, &slog.HandlerOptions{Level: slog.LevelWarn})
	slog.SetDefault(slog.New(unisono.NewLogHandler(sends.LogHandler(written))))
	t.Cleanup(func() {
		afterwards.Wait()
		sends.Finish()
		slog.SetDefault(before)
	})
	return seen
}

// Until does not let the test wait for what is gathered.
func (w *watched) Until(t *testing.T, isSo func() bool) {
	t.Helper()
	w.Collector.Until(t, func() bool { w.sends.Flush(); return isSo() })
}

// of gives the steps and the lines of a chain, as soon as there are so many.
func (w *watched) of(t *testing.T, chain string, steps, lines int) ([]telemetrytest.Step, []telemetrytest.Line) {
	t.Helper()
	var (
		those []telemetrytest.Step
		texts []telemetrytest.Line
	)
	w.Until(t, func() bool {
		those = slices.DeleteFunc(w.Steps(), func(step telemetrytest.Step) bool { return step.Chain != chain })
		texts = slices.DeleteFunc(w.Lines(), func(line telemetrytest.Line) bool { return line.Chain != chain })
		return len(those) >= steps && len(texts) >= lines
	})
	return those, texts
}

// expect waits until a chain is there, and tells when it is not as it should be.
func (w *watched) expect(t *testing.T, chain string, steps ...string) []telemetrytest.Step {
	t.Helper()
	those, _ := w.of(t, chain, len(steps), 0)
	if found := w.Chain(chain); !slices.Equal(found, steps) {
		t.Errorf("expected:\n%s\nfound:\n%s", strings.Join(steps, "\n"), strings.Join(found, "\n"))
	}
	return those
}

func named(t *testing.T, steps []telemetrytest.Step, name string) telemetrytest.Step {
	t.Helper()
	at := slices.IndexFunc(steps, func(step telemetrytest.Step) bool { return step.Name == name })
	if at < 0 {
		t.Fatalf("no %s in %+v", name, steps)
	}
	return steps[at]
}

// logic writes lines, makes a step, and says in the title of the book where it is in the chain.
type logic struct {
	booksv1.UnimplementedBooksServiceHandler
	booksv1.UnimplementedCopiesServiceHandler
}

func (logic) FindBooks(context.Context, *booksv1.FindBooksRequest) (*booksv1.FindBooksResponse, error) {
	return &booksv1.FindBooksResponse{}, nil
}

func (logic) GetBook(ctx context.Context, request *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	slog.ErrorContext(ctx, "in the call")
	slog.InfoContext(ctx, "of no interest")
	lookAtTheShelf(ctx)
	afterwards.Go(func() {
		time.Sleep(later)
		slog.ErrorContext(ctx, "after the answer")
	})
	if request.GetId() == "slow" {
		<-ctx.Done()
		return nil, ctx.Err()
	}
	headers := http.Header{}
	propagation.TraceContext{}.Inject(ctx, propagation.HeaderCarrier(headers))
	return booksv1.GetBookResponse_builder{Book: book(headers.Get("Traceparent"))}.Build(), nil
}

func lookAtTheShelf(ctx context.Context) {
	ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("library").Start(ctx, "look at the shelf")
	defer step.End()
	step.SetAttributes(attribute.Int("shelf", 7))
	slog.ErrorContext(ctx, "in a step of the logic")
}

func (logic) TakeCopy(ctx context.Context, _ *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	slog.ErrorContext(ctx, "begun")
	time.Sleep(later)
	slog.ErrorContext(ctx, "done")
	return booksv1.TakeCopyResponse_builder{Book: book("A title")}.Build(), nil
}

func book(title string) *booksv1.Book {
	return booksv1.Book_builder{
		Id: proto.String("a-book"), Title: proto.String(title), Author: proto.String("Somebody"), Copies: proto.Int32(0),
		Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
	}.Build()
}

// anything carries out the other options of the contract by doing nothing.
type anything struct {
	unisono.BaseExtension

	of []protoreflect.ExtensionType
}

func (a anything) Options() []protoreflect.ExtensionType { return a.of }

func ofTheBooks(t *testing.T, extensions ...unisono.Extension) *unisono.Program {
	t.Helper()
	program, err := unisono.NewProgram("test", "0.0.0", []unisono.Contract{booksv1.UnisonoContract()}, append(extensions, unisono.InputCheck()))
	if err != nil {
		t.Fatal(err)
	}
	return program
}

func component(t *testing.T, program *unisono.Program, services ...func(*connect.Server)) *unisono.Component {
	t.Helper()
	made, err := program.Component(services...)
	if err != nil {
		t.Fatal(err)
	}
	return made
}

func open(t *testing.T, program *unisono.Program, components ...*unisono.Component) string {
	t.Helper()
	routes, err := program.Open(components...)
	if err != nil {
		t.Fatal(err)
	}
	listener, err := new(net.ListenConfig).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, stop := context.WithCancel(t.Context())
	ends := make(chan error, 1)
	go func() { ends <- program.Serve(ctx, listener, routes) }()
	t.Cleanup(func() {
		stop()
		if err := <-ends; err != nil {
			t.Error(err)
		}
	})
	return "http://" + listener.Addr().String()
}

// program gives the address of one with the logic from above.
func (w *watched) program(t *testing.T) string {
	t.Helper()
	program := ofTheBooks(t, w.sends.Calls(), unisono.LogCalls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	return open(t, program, component(t, program, func(server *connect.Server) {
		booksv1.RegisterBooksServiceHandler(server, logic{})
		booksv1.RegisterCopiesServiceHandler(server, logic{})
	}))
}

// chain gives the number of a chain, and the header by which it comes.
func chain(number int, flags string) (id, header string) {
	id = fmt.Sprintf("%032x", number)
	return id, "00-" + id + "-" + caller + "-" + flags
}

// call calls a method over Connect, and gives the status and the answer.
func call(ctx context.Context, t *testing.T, address, input string, headers map[string]string) (int, string) {
	t.Helper()
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, address, strings.NewReader(input))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Accept", "application/json, text/event-stream")
	for name, value := range headers {
		request.Header.Set(name, value)
	}
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		if ctx.Err() == nil {
			t.Fatal(err)
		}
		return 0, ""
	}
	defer func() { _ = answer.Body.Close() }()
	said, err := io.ReadAll(answer.Body)
	if err != nil {
		t.Fatal(err)
	}
	return answer.StatusCode, string(said)
}

func TestALineBelongsToTheStepInWhichItWasWritten(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(1, "01")
	status, said := call(t.Context(), t, seen.program(t)+"/"+getBook, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	if status != http.StatusOK {
		t.Fatal(said)
	}
	steps, lines := seen.of(t, id, 2, 3)
	seen.expect(t, id, "test server "+getBook, "  test internal look at the shelf")
	method, shelf := named(t, steps, getBook), named(t, steps, "look at the shelf")
	for at, expected := range [][2]string{{"in the call", method.ID}, {"in a step of the logic", shelf.ID}, {"after the answer", method.ID}} {
		line := lines[at]
		if line.Text != expected[0] || line.Step != expected[1] || line.Level != "ERROR" {
			t.Errorf("expected %q, found %+v", expected, line)
		}
		// The method and the number are there once, in the words of OpenTelemetry.
		if len(line.Fields) != 1 || line.Fields["rpc.method"] != getBook {
			t.Errorf("%+v", line)
		}
	}
	if written := seen.log.String(); !strings.Contains(written, `msg="in the call" method=/`+getBook+" trace="+id) {
		t.Errorf("the log itself: %s", written)
	}
	// The logic can name its step to somebody whom it calls by itself.
	var answer struct {
		Book struct{ Title string }
	}
	if err := json.Unmarshal([]byte(said), &answer); err != nil || answer.Book.Title != "00-"+id+"-"+method.ID+"-01" {
		t.Errorf("%s, %v", said, err)
	}
	if method.Parent != caller || shelf.Attributes["shelf"] != "7" {
		t.Errorf("%+v", steps)
	}
	// What it still does does not make the call longer.
	if method.Took >= later {
		t.Errorf("it took %s", method.Took)
	}
	if strings.Contains(seen.Raw(), "of no interest") {
		t.Error("the log does not take it")
	}
}

// Nobody waits for it any more, and it is still a part of what was asked for.
func TestAChangeStaysInItsChainWhenItsCallerHasLeft(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(2, "01")
	ctx, end := context.WithTimeout(t.Context(), later/3)
	defer end()
	call(ctx, t, seen.program(t)+"/"+takeCopy, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	_, lines := seen.of(t, id, 1, 2)
	step := seen.expect(t, id, "test server "+takeCopy)[0]
	if step.Took < later {
		t.Errorf("it took %s", step.Took)
	}
	for at, expected := range []string{"begun", "done"} {
		if lines[at].Text != expected || lines[at].Step != step.ID {
			t.Errorf("%+v", lines[at])
		}
	}
}

func TestAReadWhoseCallerHasLeftEndsThere(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(3, "01")
	ctx, end := context.WithTimeout(t.Context(), time.Second)
	defer end()
	call(ctx, t, seen.program(t)+"/"+getBook, `{"id":"slow"}`, map[string]string{"Traceparent": parent})
	seen.expect(t, id, "test server "+getBook+" canceled", "  test internal look at the shelf")
}

// Whoever has begun the chain has decided it. The lines are there all the same.
func TestAChainThatNobodyRecordsIsNotRecordedHere(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	address := seen.program(t) + "/" + getBook
	silent, parent := chain(4, "00")
	call(t.Context(), t, address, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	other, parent := chain(5, "01")
	call(t.Context(), t, address, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	seen.of(t, other, 2, 3)
	if steps, _ := seen.of(t, silent, 0, 3); len(steps) > 0 {
		t.Errorf("%+v", steps)
	}
}

// An agent names its chain in the message, and a gateway another one in the header.
func TestAToolIsInTheChainOfItsMessageAndSaysWhatBroughtIt(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	ofTheAgent, inMessage := chain(6, "01")
	ofTheGateway, byHTTP := chain(7, "01")
	asked := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-book"},"_meta":{"traceparent":"` + inMessage + `"}}}`
	address := seen.program(t) + "/mcp"
	call(t.Context(), t, address, asked, map[string]string{"Traceparent": byHTTP})
	method := named(t, seen.expect(t, ofTheAgent, "test server "+getBook, "  test internal look at the shelf"), getBook)
	if method.Parent != caller || !slices.Equal(method.Links, []string{ofTheGateway}) {
		t.Errorf("%+v", method)
	}
	seen.expect(t, ofTheGateway, "test server POST /mcp")
	// When both are the same, or the agent names none, the tool is a step inside of the message.
	for number, message := range map[int]string{8: strings.Replace(asked, ofTheAgent, fmt.Sprintf("%032x", 8), 1), 9: strings.Replace(asked, "traceparent", "other", 1)} {
		id, header := chain(number, "01")
		call(t.Context(), t, address, message, map[string]string{"Traceparent": header})
		steps := seen.expect(t, id, "test server POST /mcp", "  test server "+getBook, "    test internal look at the shelf")
		if method := named(t, steps, getBook); len(method.Links) > 0 {
			t.Errorf("%+v", method)
		}
		if message := named(t, steps, "POST /mcp"); message.Attributes["http.route"] != "/mcp" || message.Attributes["http.request.method"] != http.MethodPost || len(message.Attributes) != 2 {
			t.Errorf("%+v", message)
		}
	}
}

// The word of a stranger would be the name of a step.
func TestAVerbThatNobodyKnowsIsNotSaid(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(10, "01")
	request, err := http.NewRequestWithContext(t.Context(), "SAID-BY-A-STRANGER", seen.program(t)+"/mcp", http.NoBody)
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Traceparent", parent)
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	_ = answer.Body.Close()
	if step := seen.expect(t, id, "test server HTTP /mcp")[0]; step.Attributes["http.request.method"] != "_OTHER" {
		t.Errorf("%+v", step)
	}
	if strings.Contains(seen.Raw(), "STRANGER") {
		t.Error("it is said")
	}
}

// says ends each call with this error.
type says struct {
	booksv1.UnimplementedBooksServiceHandler

	code *connect.Code
}

func (s says) GetBook(context.Context, *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	if *s.code == 0 {
		panic("a panic of the logic")
	}
	return nil, connect.NewError(*s.code, "The words of an error.")
}

// The program has done well when it says that there is no such book. For whoever has asked, every error is one.
func TestAStepHasFailedWhenTheProgramHas(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	var code connect.Code
	program := ofTheBooks(t, seen.sends.Calls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	books := component(t, program, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, says{code: &code}) })
	near := booksv1.NewBooksServiceClient(program.Nearby(books))
	away, err := program.At(open(t, program, books))
	if err != nil {
		t.Fatal(err)
	}
	type ending struct {
		id, said, mark string
	}
	var those []ending
	for one, hasFailed := range map[connect.Code]bool{
		connect.CodeCanceled: false, connect.CodeUnknown: true, connect.CodeInvalidArgument: false, connect.CodeDeadlineExceeded: true,
		connect.CodeNotFound: false, connect.CodeAlreadyExists: false, connect.CodePermissionDenied: false,
		connect.CodeResourceExhausted: false, connect.CodeFailedPrecondition: false, connect.CodeAborted: false,
		connect.CodeOutOfRange: false, connect.CodeUnimplemented: true, connect.CodeInternal: true, connect.CodeUnavailable: true,
		connect.CodeDataLoss: true, connect.CodeUnauthenticated: false, 0: true,
	} {
		code = one
		said, mark := cmpCode(one), ""
		if hasFailed {
			mark = "!"
		}
		for _, books := range []booksv1.BooksServiceClient{near, booksv1.NewBooksServiceClient(away)} {
			id, parent := chain(100+len(those), "01")
			ctx, info := connect.NewClientContext(t.Context())
			info.RequestHeader().Set("Traceparent", parent)
			// Outside of any call the logic begins its own.
			ctx = trace.ContextWithRemoteSpanContext(ctx, trace.SpanContextFromContext(propagation.TraceContext{}.Extract(ctx, propagation.MapCarrier{"traceparent": parent})))
			if _, err := books.GetBook(ctx, booksv1.GetBookRequest_builder{Id: proto.String("a-book")}.Build()); err == nil {
				t.Fatalf("%s: an answer", said)
			}
			those = append(those, ending{id, said, mark})
		}
	}
	for _, one := range those {
		for _, step := range seen.expect(t, one.id, "test client "+getBook+" "+one.said+"!", "  test server "+getBook+" "+one.said+one.mark) {
			if (step.Attributes["error.type"] == one.said) != step.HasFailed || step.Attributes["rpc.status_code"] != one.said || step.Why != "" {
				t.Errorf("%+v", step)
			}
		}
	}
	if raw := seen.Raw(); strings.Contains(raw, "The words of an error") || strings.Contains(raw, "a panic of the logic") {
		t.Error("the words of an error are there")
	}
}

func cmpCode(code connect.Code) string {
	if code == 0 {
		return "internal"
	}
	return code.String()
}

func TestAStepSaysWhatTheConventionsWant(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	books := component(t, program, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, logic{}) })
	address := open(t, program, books)
	away, err := program.At(address)
	if err != nil {
		t.Fatal(err)
	}
	// Such a job has a step around it, which begins the chain.
	for where, client := range map[string]*connect.Client{"near": program.Nearby(books), "away": away} {
		ctx, job := seen.sends.TracerProvider().Tracer("library").Start(t.Context(), "count the books")
		if _, err := booksv1.NewBooksServiceClient(client).FindBooks(ctx, &booksv1.FindBooksRequest{}); err != nil {
			t.Fatal(err)
		}
		job.End()
		steps := seen.expect(t, job.SpanContext().TraceID().String(),
			"test internal count the books", "  test client "+findBooks, "    test server "+findBooks)
		for _, step := range steps {
			expected := map[string]string{"rpc.system.name": "connectrpc", "rpc.method": findBooks}
			switch {
			case step.Kind == "internal":
				expected = nil
			case step.Kind == "client" && where == "away":
				expected["server.address"], expected["server.port"] = "127.0.0.1", address[strings.LastIndex(address, ":")+1:]
			}
			if !maps.Equal(step.Attributes, expected) {
				t.Errorf("%s: %+v", where, step)
			}
		}
	}
}

// searches looks for the books in a step of its own.
type searches struct {
	booksv1.UnimplementedCopiesServiceHandler

	books booksv1.BooksServiceClient
}

func (s searches) TakeCopy(ctx context.Context, _ *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("library").Start(ctx, "look for the book")
	defer step.End()
	if _, err := s.books.FindBooks(ctx, &booksv1.FindBooksRequest{}); err != nil {
		return nil, err
	}
	panic("a panic of the logic")
}

func TestACallInsideOfAStepOfTheLogicBelongsToIt(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	books := component(t, program, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, logic{}) })
	copies := component(t, program, func(server *connect.Server) {
		booksv1.RegisterCopiesServiceHandler(server, searches{books: booksv1.NewBooksServiceClient(program.Nearby(books))})
	})
	id, parent := chain(90, "01")
	call(t.Context(), t, open(t, program, copies)+"/"+takeCopy, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	seen.expect(t, id, "test server "+takeCopy+" internal!", "  test internal look for the book", "    test client "+findBooks, "      test server "+findBooks)
	if strings.Contains(seen.Raw(), "a panic of the logic") {
		t.Error("the words of the panic are there")
	}
}

// Such as one for a message that has come by another way than a call.
func TestACallForWhatHasAPlaceBelongsThere(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(91, "01")
	came := &connect.Header{}
	came.Set("Traceparent", parent)
	place, _ := unisono.ReadTrace(came)
	goes := &unisono.Outgoing{Path: "/" + findBooks, Address: "http://books.test", Header: &connect.Header{}}
	_, follows := seen.sends.Calls().FollowOut(unisono.WithTrace(t.Context(), place), goes)
	follows(unisono.End{})
	step := seen.expect(t, id, "test client "+findBooks)[0]
	if step.Parent != caller || goes.Header.Get("Traceparent") != "00-"+id+"-"+step.ID+"-01" {
		t.Errorf("%+v, %v", step, goes.Header)
	}
	if step.Attributes["server.address"] != "books.test" || step.Attributes["server.port"] != "80" {
		t.Errorf("%+v", step)
	}
}

func TestACallOverTLSNamesThePortOfIt(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	id, parent := chain(92, "01")
	came := &connect.Header{}
	came.Set("Traceparent", parent)
	place, _ := unisono.ReadTrace(came)
	goes := &unisono.Outgoing{Path: "/" + findBooks, Address: "https://books.test/books", Header: &connect.Header{}}
	_, follows := seen.sends.Calls().FollowOut(unisono.WithTrace(t.Context(), place), goes)
	follows(unisono.End{})
	if step := seen.expect(t, id, "test client "+findBooks)[0]; step.Attributes["server.port"] != "443" {
		t.Errorf("%+v", step)
	}
}

// Without a step around it a call that goes out begins the chain.
func TestACallOutsideOfAnyOtherBeginsAChain(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	books := component(t, program, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, logic{}) })
	if _, err := booksv1.NewBooksServiceClient(program.Nearby(books)).FindBooks(t.Context(), &booksv1.FindBooksRequest{}); err != nil {
		t.Fatal(err)
	}
	seen.Until(t, func() bool { return len(seen.Steps()) == 2 })
	first := seen.Steps()[slices.IndexFunc(seen.Steps(), func(step telemetrytest.Step) bool { return step.Kind == "client" })]
	if first.Parent != "" {
		t.Errorf("%+v", first)
	}
	seen.expect(t, first.Chain, "test client "+findBooks, "  test server "+findBooks)
}

func TestALineSaysWhatTheLogSays(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	log := slog.Default()
	log.Warn("a line", "why", fmt.Errorf("it broke: %w", errors.New("a cause")), "number", 7, "is", true, "some", []string{"a", "b"},
		slog.Group("shelf", "row", 2, "why", errors.New("too high")), "lazy", lazy{})
	log.With("shop", 7, "why", errors.New("closed")).WithGroup("shelf").With("row", 3).Error("in a group", "book", "a-book")
	log.WithGroup("nothing").Warn("no more")
	log.Info("not taken")
	log.With("shop", 7).Info("not taken either")
	seen.sends.Finish()
	expected := []telemetrytest.Line{
		{Level: "WARN", Text: "a line", Fields: map[string]string{
			"why": "it broke: a cause", "number": "7", "is": "true", "some": "[a b]", "shelf": "{row=2 why=too high}", "lazy": "a reason",
		}},
		{Level: "ERROR", Text: "in a group", Fields: map[string]string{"shop": "7", "why": "closed", "shelf": "{book=a-book row=3}"}},
		{Level: "WARN", Text: "no more", Fields: map[string]string{}},
	}
	lines := seen.Lines()
	for at := range lines {
		lines[at].Program = ""
	}
	if fmt.Sprintf("%+v", lines) != fmt.Sprintf("%+v", expected) {
		t.Errorf("%+v", lines)
	}
	if written := seen.log.String(); strings.Count(written, "\n") != 3 || !strings.Contains(written, `msg="in a group" shop=7 why=closed shelf.row=3 shelf.book=a-book`) {
		t.Errorf("the log itself: %s", written)
	}
}

// late is an error that nobody asks for its words when there is none.
type late struct{ after time.Duration }

func (l *late) Error() string { return "too late: " + l.after.String() }

// wild cannot say what it is.
type wild struct{ secret string }

func (wild) MarshalText() ([]byte, error) { panic("not me") }

// mute can, and does not.
type mute struct{ secret string }

func (mute) MarshalText() ([]byte, error) { return nil, errors.New("not now") }

// What keeps a secret out of the log keeps it out of the collector too, and what the log can say breaks no call.
func TestALineSaysNoMoreThanTheLogDoes(t *testing.T) { //nolint:paralleltest // See watch.
	var (
		none    *late
		noTime  *time.Time
		when    = time.Date(2026, 12, 31, 5, 6, 7, 0, time.UTC)
		said    = map[string]string{}
		written strings.Builder
		one     []any
	)
	for _, field := range []struct {
		name string
		says any
		text string
	}{
		{"own", auth.NewOwnToken("http://issuer.test", "shop", "a-secret"), "the token of shop"},
		{"code", connect.CodeNotFound, "not_found"},
		{"kind", descriptorpb.FieldDescriptorProto_TYPE_ENUM, "TYPE_ENUM"},
		{"took", 1500 * time.Millisecond, "1.5s"},
		{"when", when, "2026-12-31T05:06:07.000Z"},
		{"bytes", []byte("a shelf"), "a shelf"},
		{"quoted", errors.New("no `\"such\"`\nbook"), "no `\"such\"`\nbook"},
		{"ticks", errors.New("`such`"), "`such`"},
		{"none", none, "<nil>"},
		{"noTime", noTime, "<nil>"},
		{"nil", nil, "<nil>"},
		{"row", struct{ Row int }{7}, "{Row:7}"},
		{"wild", wild{"a-secret"}, "!PANIC: not me"},
		{"mute", mute{"a-secret"}, "!ERROR:not now"},
	} {
		one, said[field.name] = append(one, slog.Any(field.name, field.says)), field.text
	}
	seen := watch(t)
	slog.Warn("a line", one...)
	slog.Default().With(one...).Warn("a line")
	slog.Warn("a line", slog.Group("of", one...))
	seen.sends.Finish()
	for _, name := range slices.Sorted(maps.Keys(said)) {
		fmt.Fprintf(&written, " %s=%s", name, said[name])
	}
	lines := seen.Lines()
	if len(lines) != 3 || !maps.Equal(lines[0].Fields, said) || !maps.Equal(lines[1].Fields, said) || lines[2].Fields["of"] != "{"+written.String()[1:]+"}" {
		t.Errorf("%+v", lines)
	}
	if strings.Contains(seen.Raw(), "a-secret") {
		t.Error("the collector knows the secret")
	}
	for name, text := range said {
		if log := seen.log.String(); strings.Count(log, name+"="+text)+strings.Count(log, name+"="+strconv.Quote(text)) != 3 {
			t.Errorf("the log says something else of %s:\n%s", name, log)
		}
	}
}

// lazy is an error that has something else to say to a log.
type lazy struct{}

func (lazy) Error() string { return "what nobody should read" }

func (lazy) LogValue() slog.Value { return slog.AnyValue(errors.New("a reason")) }

// moody takes nothing of what is quiet.
type moody struct {
	slog.Handler

	isQuiet bool
}

func (m moody) Enabled(context.Context, slog.Level) bool { return !m.isQuiet }

func (m moody) WithAttrs([]slog.Attr) slog.Handler { return moody{m.Handler, true} }

func (m moody) WithGroup(string) slog.Handler { return moody{m.Handler, true} }

func TestALineThatTheLogDoesNotTakeGoesNowhere(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	log := slog.New(seen.sends.LogHandler(moody{Handler: slog.DiscardHandler}))
	log.Debug("taken")
	log.With("shop", 7).Error("not taken")
	log.WithGroup("shelf").Error("not taken either")
	seen.sends.Finish()
	if lines := seen.Lines(); len(lines) != 1 || lines[0].Text != "taken" {
		t.Errorf("%+v", lines)
	}
}

// Another line may name a method or a number of something else.
func TestALineKeepsWhatItSaysItself(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	ctx, follows := seen.sends.Calls().Follow(t.Context(), &unisono.Call{Path: "/a.B/C", Method: &unisono.Method{}, Header: &connect.Header{}})
	slog.WarnContext(ctx, "a line", "method", "/a.B/D", "trace", "of-another")
	follows(unisono.End{})
	seen.sends.Finish()
	fields := seen.Lines()[0].Fields
	if fields["method"] != "/a.B/D" || fields["trace"] != "of-another" || fields["rpc.method"] != "a.B/C" {
		t.Errorf("%v", fields)
	}
}
