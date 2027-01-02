package authz_test

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/authz/go/authz"
	"github.com/amsokol/unisono/extensions/authz/go/authztest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	authzv1 "github.com/amsokol/unisono/library/go/generated/unisono/authz/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// These are three components, and each does what the test says: the loans, the copies and the books.
type (
	loans struct {
		loansv1.UnimplementedLoansServiceHandler

		of *chain
	}
	copies struct {
		booksv1.UnimplementedCopiesServiceHandler

		of *chain
	}
	shelves struct {
		booksv1.UnimplementedBooksServiceHandler

		of *chain
	}
)

func (l loans) LendBook(ctx context.Context, asked *loansv1.LendBookRequest) (*loansv1.LendBookResponse, error) {
	loan := loansv1.Loan_builder{BookId: new(asked.GetBookId()), Title: new("Dracula"), Due: &timestamppb.Timestamp{Seconds: 1}}.Build()
	return loansv1.LendBookResponse_builder{Loan: loan}.Build(), l.of.lends(ctx)
}

func aBook(id string) *booksv1.Book {
	return booksv1.Book_builder{
		Id: &id, Title: new("Dracula"), Author: new("Bram Stoker"), Copies: new(int32(1)), Genre: booksv1.Genre_GENRE_NOVEL.Enum(),
	}.Build()
}

func (c copies) TakeCopy(ctx context.Context, asked *booksv1.TakeCopyRequest) (*booksv1.TakeCopyResponse, error) {
	return booksv1.TakeCopyResponse_builder{Book: aBook(asked.GetId())}.Build(), c.of.takes(ctx)
}

func (s shelves) GetBook(ctx context.Context, asked *booksv1.GetBookRequest) (*booksv1.GetBookResponse, error) {
	return booksv1.GetBookResponse_builder{Book: aBook(asked.GetId())}.Build(), s.of.reads(ctx)
}

func (s shelves) WatchReturns(ctx context.Context, _ *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	return s.of.watches(ctx, func() error { return to.Send(&booksv1.WatchReturnsResponse{}) })
}

// A chain is a program in which the loans call the copies and these the books, as long as a test says nothing else.
type chain struct {
	open

	// elsewhere is the program where the copies and the books are, and nil when they are in this one.
	elsewhere *chain

	toCopies booksv1.CopiesServiceClient
	toBooks  booksv1.BooksServiceClient

	lends, takes, reads func(context.Context) error
	watches             func(ctx context.Context, says func() error) error
}

func (c *chain) take(ctx context.Context) error {
	_, err := c.toCopies.TakeCopy(ctx, booksv1.TakeCopyRequest_builder{Id: new("dracula")}.Build())
	return err
}

func (c *chain) read(ctx context.Context) error {
	_, err := c.toBooks.GetBook(ctx, booksv1.GetBookRequest_builder{Id: new("dracula")}.Build())
	return err
}

// hear hears the whole stream.
func (c *chain) hear(ctx context.Context) error {
	heard, err := c.toBooks.WatchReturns(ctx, &booksv1.WatchReturnsRequest{})
	if err != nil {
		return err
	}
	defer func() { _ = heard.Close() }()
	for err == nil {
		_, err = heard.Receive()
	}
	if errors.Is(err, io.EOF) {
		return nil
	}
	return err
}

func does(context.Context) error { return nil }

// The permissions of the three methods, as whoever decides is asked for them: in this order, and no others.
var ofTheChain = []string{"books.hear", "books.read", "copies.take", "loans.lend"}

// chained starts such a program.
func chained(t *testing.T, rights *authz.Authz, between ...unisono.Extension) *chain {
	t.Helper()
	c := &chain{}
	c.start(t, rights, between...)
	return c
}

// start starts it. Some of its methods need what is no part of the question: a permission on one thing, and one of a
// component that is not here.
func (c *chain) start(t *testing.T, rights *authz.Authz, between ...unisono.Extension) {
	t.Helper()
	ofBooks := books(t, func(name string, options *descriptorpb.MethodOptions) {
		said := authzv1.ToCall_builder{NeedsNothing: new(true)}.Build()
		switch name {
		case "GetBook":
			said = needs("books.read")
		case "WatchReturns":
			proto.SetExtension(options, authv1.E_Callers, authv1.Callers_CALLERS_SIGNED_IN)
			said = needs("books.hear")
		case "TakeCopy":
			said = needs("copies.take")
		case "ReturnCopy":
			said = needs("copies.return")
			said.SetOn(authzv1.Thing_builder{Type: new("book"), Id: new("id")}.Build())
		case "DecideOrder":
			said = needs("orders.decide")
		}
		proto.SetExtension(options, authzv1.E_ToCall, said)
	})
	ofLoans := contract(t, func(lend, _ *descriptorpb.MethodOptions) {
		proto.SetExtension(lend, authzv1.E_ToCall, needs("loans.lend"))
	})
	c.reads, c.watches = does, func(_ context.Context, says func() error) error { return says() }
	c.lends, c.takes = c.take, c.read
	program, err := c.program(t, rights, []unisono.Contract{ofLoans, ofBooks}, between...)
	if err != nil {
		t.Fatal(err)
	}
	component := func(register func(*connect.Server)) *unisono.Component {
		component, err := program.Component(register)
		if err != nil {
			t.Fatal(err)
		}
		return component
	}
	desk := component(func(server *connect.Server) { loansv1.RegisterLoansServiceHandler(server, loans{of: c}) })
	if c.elsewhere != nil {
		way, err := program.At(c.elsewhere.address)
		if err != nil {
			t.Fatal(err)
		}
		c.toBooks, c.toCopies = booksv1.NewBooksServiceClient(way), booksv1.NewCopiesServiceClient(way)
		c.opens(t, program, desk)
		return
	}
	onShelves := component(func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, shelves{of: c}) })
	ofCopies := component(func(server *connect.Server) { booksv1.RegisterCopiesServiceHandler(server, copies{of: c}) })
	c.toBooks, c.toCopies = booksv1.NewBooksServiceClient(program.Nearby(onShelves)), booksv1.NewCopiesServiceClient(program.Nearby(ofCopies))
	c.opens(t, program, desk, onShelves, ofCopies)
}

func giveAll(rights *authztest.Rights) {
	for _, one := range ofTheChain {
		rights.Give("anna", one, library)
	}
}

// many calls something a hundred times, a part of them side by side.
func many(ctx context.Context, do func(context.Context) error) error {
	var (
		all    sync.WaitGroup
		failed = make(chan error, 100)
	)
	for range 20 {
		all.Go(func() {
			for range 5 {
				if err := do(ctx); err != nil {
					failed <- err
				}
			}
		})
	}
	all.Wait()
	close(failed)
	return <-failed
}

// However many components a call goes through, and however often, whoever decides is asked once.
func TestACallAsksOnce(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension)
	question := `{
		"subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
		"resource": {"type": "application", "id": "library"},
		"evaluations": [`
	for place, one := range ofTheChain {
		question += strings.Repeat(",", min(place, 1)) + `{"action": {"name": "` + one + `", "properties": {"to": "call"}}}`
	}
	question += "]}"
	for name, lends := range map[string]func(context.Context) error{
		"one after the other": open.take,
		"two in a row": func(ctx context.Context) error {
			if err := open.take(ctx); err != nil {
				return err
			}
			return open.read(ctx)
		},
		"a hundred": func(ctx context.Context) error { return many(ctx, open.take) },
	} {
		open.lends = lends
		for way, client := range open.ways() {
			expect(t, name+" over "+way, open.lend(t, client, "anna", "dracula"), "ok")
			came := rights.Asked()
			if len(came) != 1 || came[0].Path != "/access/v1/evaluations" {
				t.Fatalf("%s over %s: it was asked %d times: %v", name, way, len(came), came)
			}
			same(t, came[0].Body, question)
		}
	}
	// A permission that is taken away is gone with the next call.
	rights.TakeAll()
	for _, one := range ofTheChain[:3] {
		rights.Give("anna", one, library)
	}
	expect(t, "without loans.lend", open.lend(t, open.nearby, "anna", "dracula"), mayNot)
	rights.TakeAll()
	rights.Give("anna", "loans.lend", library)
	open.lends = func(ctx context.Context) error {
		expect(t, "without copies.take", open.take(ctx), mayNot)
		return nil
	}
	rights.Asked()
	expect(t, "with loans.lend", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if came := rights.Asked(); len(came) != 1 {
		t.Errorf("to be refused it was asked %d times", len(came))
	}
}

// Whoever needs nothing asks nobody, and the first neighbour that needs something asks for all of them.
func TestAMethodThatNeedsNothingAsksNobody(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension)
	for name, one := range map[string]struct {
		calls func(context.Context) error
		asks  int
	}{"nobody": {does, 0}, "a neighbour": {open.read, 1}, "many neighbours": {func(ctx context.Context) error { return many(ctx, open.take) }, 1}} {
		expect(t, name, open.listing(t, one.calls)(open.by(t, "anna")), "ok")
		if came := rights.Asked(); len(came) != one.asks {
			t.Errorf("when it calls %s it was asked %d times", name, len(came))
		}
	}
}

type listens struct {
	booksv1.UnimplementedOrdersServiceHandler

	do func(context.Context) error
}

// listing gives the call of a method that needs no permission, and does this.
func (c *chain) listing(t *testing.T, does func(context.Context) error) func(context.Context) error {
	t.Helper()
	component, err := c.library.Component(func(server *connect.Server) { booksv1.RegisterOrdersServiceHandler(server, listens{do: does}) })
	if err != nil {
		t.Fatal(err)
	}
	client := booksv1.NewOrdersServiceClient(c.library.Nearby(component))
	return func(ctx context.Context) error {
		_, err := client.ListOrderDecisions(ctx, &booksv1.ListOrderDecisionsRequest{})
		return err
	}
}

func (l listens) ListOrderDecisions(ctx context.Context, _ *booksv1.ListOrderDecisionsRequest) (*booksv1.ListOrderDecisionsResponse, error) {
	return booksv1.ListOrderDecisionsResponse_builder{Mark: new("now")}.Build(), l.do(ctx)
}

// A permission on a thing is asked for by itself, and every time: only the input says what it is about.
func TestAPermissionOnAThingIsAskedForEachTime(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	rights.Give("anna", "copies.return", dracula)
	open := chained(t, extension)
	back := func(ctx context.Context) error {
		_, err := open.toCopies.ReturnCopy(ctx, booksv1.ReturnCopyRequest_builder{Id: new("dracula")}.Build())
		if connect.CodeOf(err) != connect.CodeUnimplemented {
			t.Errorf("it says %v", err)
		}
		return nil
	}
	open.lends = func(ctx context.Context) error {
		_ = back(ctx)
		return back(ctx)
	}
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	var paths []string
	for _, one := range rights.Asked() {
		paths = append(paths, one.Path)
	}
	if !slices.Equal(paths, []string{"/access/v1/evaluations", "/access/v1/evaluation", "/access/v1/evaluation"}) {
		t.Errorf("it was asked at %v", paths)
	}
}

// In another program the neighbour asks by itself, once for the call that has come there.
func TestEachProgramAsksOnce(t *testing.T) {
	t.Parallel()
	ofBooks, rightsOfBooks := asked(t)
	giveAll(rightsOfBooks)
	elsewhere := chained(t, ofBooks)
	ofLoans, rightsOfLoans := asked(t)
	giveAll(rightsOfLoans)
	here := &chain{open: open{issuer: elsewhere.issuer}, elsewhere: elsewhere}
	here.start(t, ofLoans)
	here.lends = func(ctx context.Context) error {
		_ = here.take(ctx)
		return here.take(ctx)
	}
	expect(t, "", here.lend(t, here.nearby, "anna", "dracula"), "ok")
	ofOne, ofOther := rightsOfLoans.Asked(), rightsOfBooks.Asked()
	// Of the permissions of the other program this one does not ask, though it knows their contract.
	if len(ofOne) != 1 || ofOne[0].Path != "/access/v1/evaluation" || !strings.Contains(ofOne[0].Body, `"loans.lend"`) {
		t.Errorf("the program of the loans asked %v", ofOne)
	}
	if len(ofOther) != 2 {
		t.Errorf("for two calls that of the books asked %d times", len(ofOther))
	}
	rightsOfBooks.TakeAll()
	here.lends = here.take
	var said string
	here.lends = func(ctx context.Context) error {
		said = says(here.take(ctx))
		return nil
	}
	expect(t, "", here.lend(t, here.nearby, "anna", "dracula"), "ok")
	if said != mayNot {
		t.Errorf("whoever may not in the other program hears %q", said)
	}
}

// In the memory of one process nothing but the pass itself tells two programs apart.
func TestTwoProgramsInOneProcessAskEach(t *testing.T) {
	t.Parallel()
	ofBooks, rightsOfBooks := asked(t)
	giveAll(rightsOfBooks)
	beside := chained(t, ofBooks)
	ofLoans, rightsOfLoans := asked(t)
	giveAll(rightsOfLoans)
	here := &chain{open: open{issuer: beside.issuer}}
	here.start(t, ofLoans)
	here.lends = beside.take
	expect(t, "", here.lend(t, here.nearby, "anna", "dracula"), "ok")
	if ofOne, ofOther := rightsOfLoans.Asked(), rightsOfBooks.Asked(); len(ofOne) != 1 || len(ofOther) != 1 {
		t.Errorf("one asked %d times, and the other one %d times", len(ofOne), len(ofOther))
	}
	rightsOfBooks.TakeAll()
	here.lends = func(ctx context.Context) error {
		expect(t, "without the permissions there", beside.take(ctx), mayNot)
		return nil
	}
	expect(t, "", here.lend(t, here.nearby, "anna", "dracula"), "ok")
}

// overhears keeps the headers of the last call through memory to this method.
type overhears struct {
	unisono.BaseExtension

	path  string
	heard *atomic.Pointer[connect.Header]
}

func (o overhears) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if call.Path == o.path && call.Protocol == "" {
		copied := &connect.Header{}
		for name, values := range call.Header.All() {
			copied.SetValues(name, values)
		}
		o.heard.Store(copied)
	}
	return ctx, nil
}

// All that goes along with a call to a neighbour in this program gives no pass when somebody sends it from outside.
func TestAPassDoesNotComeFromOutside(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	heard := &atomic.Pointer[connect.Header]{}
	open := chained(t, extension, overhears{path: "/library.books.v1.BooksService/GetBook", heard: heard})
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	sent := heard.Load()
	if sent == nil || sent.Get("Authorization") == "" {
		t.Fatalf("to the neighbour went %v", sent)
	}
	again := func(way *connect.Client) error {
		ctx, call := connect.NewClientContext(t.Context())
		for name, values := range sent.All() {
			call.RequestHeader().SetValues(name, values)
		}
		_, err := booksv1.NewBooksServiceClient(way).GetBook(ctx, booksv1.GetBookRequest_builder{Id: new("dracula")}.Build())
		return err
	}
	for way, client := range open.ways() {
		if way == "memory" {
			continue
		}
		rights.Asked()
		expect(t, way, again(client), "ok")
		if came := rights.Asked(); len(came) != 1 {
			t.Errorf("over %s it was asked %d times", way, len(came))
		}
	}
	rights.TakeAll()
	for way, client := range open.ways() {
		if way != "memory" {
			expect(t, way+", without the permission", again(client), mayNot)
		}
	}
}

// shows lets a call to a neighbour go out with another token.
type shows struct{ unisono.BaseExtension }

type shownKey struct{}

func (shows) Send(ctx context.Context, header *connect.Header) error {
	if token, has := ctx.Value(shownKey{}).(string); has {
		header.Set("Authorization", token)
	}
	return nil
}

// What one caller may do is nothing to another one: not to the program itself, nor to the same person with a token that
// says something else of them.
func TestThePassIsOfOneCaller(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension, shows{})
	open.issuer.Know("nightly", "secret", key(), time.Hour)
	itself := auth.NewOwnToken(open.issuer.URL, "nightly", "secret")
	askedBy := func() (subjects []string) {
		for _, one := range rights.Asked() {
			var question struct{ Subject struct{ ID string } }
			if err := json.Unmarshal([]byte(one.Body), &question); err != nil {
				t.Fatal(err)
			}
			subjects = append(subjects, question.Subject.ID)
		}
		return subjects
	}
	open.lends = func(ctx context.Context) error {
		expect(t, "the program in the call of anna", open.take(itself.During(ctx)), mayNot)
		rights.Give("nightly", "copies.take", library)
		rights.Give("nightly", "books.read", library)
		expect(t, "and when it may", open.take(itself.During(ctx)), "ok")
		return open.take(ctx)
	}
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if by := askedBy(); !slices.Equal(by, []string{"anna", "nightly", "nightly"}) {
		t.Errorf("it was asked for %v", by)
	}

	// The other way round: the program calls, and goes on in the name of a person who may not.
	rights.Give("nightly", "loans.lend", library)
	open.lends = func(ctx context.Context) error {
		expect(t, "boris in the call of the program", open.take(context.WithValue(ctx, shownKey{}, open.token("boris"))), mayNot)
		return open.take(ctx)
	}
	_, err := loansv1.NewLoansServiceClient(open.nearby).LendBook(itself.During(t.Context()), loansv1.LendBookRequest_builder{BookId: new("dracula")}.Build())
	expect(t, "the program", err, "ok")
	if by := askedBy(); !slices.Equal(by, []string{"nightly", "boris"}) {
		t.Errorf("it was asked for %v", by)
	}

	claims := open.issuer.Claims()
	claims["sub"], claims["scope"] = "anna", "only to read"
	another := "Bearer " + key().Sign(claims)
	open.lends = func(ctx context.Context) error { return open.take(context.WithValue(ctx, shownKey{}, another)) }
	expect(t, "anna with another token", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if by := askedBy(); !slices.Equal(by, []string{"anna", "anna"}) {
		t.Errorf("it was asked for %v", by)
	}
}

// The logic holds what it has been told of its caller, and can write on it. A neighbour goes by the token alone.
func TestTheLogicCannotSayWhoCalls(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	for _, one := range ofTheChain {
		rights.Give("boss", one, library)
	}
	open := chained(t, extension, shows{})
	during := func(token string, does func(ctx context.Context, caller *auth.Caller)) {
		ctx, call := connect.NewClientContext(t.Context())
		call.RequestHeader().Set("Authorization", token)
		lists := open.listing(t, func(ctx context.Context) error {
			caller, err := auth.CallerOf(ctx)
			if err == nil {
				does(ctx, caller)
			}
			return err
		})
		expect(t, "", lists(ctx), "ok")
	}
	token := open.token("anna")
	var anna auth.Caller
	during(token, func(ctx context.Context, caller *auth.Caller) {
		anna = *caller
		caller.ID = "boss"
		expect(t, "anna, who is called the boss", open.take(ctx), mayNot)
	})
	during(open.token("boss"), func(ctx context.Context, caller *auth.Caller) {
		expect(t, "the boss", open.take(ctx), "ok")
		*caller = anna
		expect(t, "anna in the call of the boss", open.take(context.WithValue(ctx, shownKey{}, token)), mayNot)
	})
}

// branches says in which of several libraries a call is: the one that the program hands on, or that of the address.
type branches struct{ unisono.BaseExtension }

type branchKey struct{}

func branchOf(ctx context.Context) string {
	branch, _ := ctx.Value(branchKey{}).(string)
	return branch
}

func (branches) FollowOut(ctx context.Context, call *unisono.Outgoing) (context.Context, func(unisono.End)) {
	call.HandOver(branchKey{}, branchOf(ctx))
	return ctx, nil
}

func (branches) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if branchOf(ctx) == "" {
		ctx = context.WithValue(ctx, branchKey{}, call.Header.Get("Branch"))
	}
	return ctx, nil
}

// A function of the application may look at more than who calls. What it says for one library is nothing to another one.
func TestThePassIsWithinOneLibrary(t *testing.T) {
	t.Parallel()
	var (
		mu    sync.Mutex
		heard []string
	)
	extension := authz.By(branchOf, func(_ context.Context, asked *authz.Question) ([]string, error) {
		mu.Lock()
		defer mu.Unlock()
		heard = append(heard, asked.Within)
		if asked.Within == "south" {
			// It takes out of the list what she may not do there.
			return slices.DeleteFunc(asked.Permissions, func(one string) bool { return one == "copies.take" }), nil
		}
		return asked.Permissions, nil
	})
	open := chained(t, extension, branches{})
	in := func(ctx context.Context, branch string) context.Context {
		return context.WithValue(ctx, branchKey{}, branch)
	}
	heardAt := func() []string {
		mu.Lock()
		defer mu.Unlock()
		defer func() { heard = nil }()
		return heard
	}
	open.lends = func(ctx context.Context) error {
		expect(t, "in the south", open.take(in(ctx, "south")), mayNot)
		expect(t, "what she may do there", open.read(in(ctx, "south")), "ok")
		return open.take(in(ctx, "north"))
	}
	ctx, call := connect.NewClientContext(t.Context())
	call.RequestHeader().Set("Authorization", open.token("anna"))
	call.RequestHeader().Set("Branch", "north")
	for way, client := range open.ways() {
		if way == "memory" {
			// The branch comes with the address.
			continue
		}
		heardAt()
		_, err := loansv1.NewLoansServiceClient(client).LendBook(ctx, loansv1.LendBookRequest_builder{BookId: new("dracula")}.Build())
		expect(t, way, err, "ok")
		if heard := heardAt(); !slices.Equal(heard, []string{"north", "south", "south"}) {
			t.Errorf("%s: it was asked within %v", way, heard)
		}
	}
	// So it is for a permission on one thing, and for a list of MCP.
	open.lends = func(ctx context.Context) error {
		_, err := open.toCopies.ReturnCopy(in(ctx, "east"), booksv1.ReturnCopyRequest_builder{Id: new("dracula")}.Build())
		if connect.CodeOf(err) != connect.CodeUnimplemented {
			t.Errorf("it says %v", err)
		}
		return nil
	}
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if heard := heardAt(); !slices.Equal(heard, []string{"", "east"}) {
		t.Errorf("on one thing it was asked within %v", heard)
	}
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, open.address+"/mcp",
		strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"tools/list"}`))
	if err != nil {
		t.Fatal(err)
	}
	for name, value := range map[string]string{
		"Accept": "application/json, text/event-stream", "Content-Type": "application/json",
		"Authorization": open.token("anna"), "Branch": "west",
	} {
		request.Header.Set(name, value)
	}
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = answer.Body.Close() }()
	if heard := heardAt(); answer.StatusCode != http.StatusOK || !slices.Equal(heard, []string{"west"}) {
		t.Errorf("for a list it was asked within %v and answered %d", heard, answer.StatusCode)
	}
}

// A stream may go on for days. What it does before its answer begins belongs to the call that has opened it, and each call
// that it makes later asks anew.
func TestAStreamKeepsNoPass(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension)
	type step struct {
		said string
		asks int
	}
	var steps []step
	takes := func(ctx context.Context) { steps = append(steps, step{says(open.take(ctx)), len(rights.Asked())}) }
	open.watches = func(ctx context.Context, says func() error) error {
		takes(ctx)
		if err := says(); err != nil {
			return err
		}
		takes(ctx)
		takes(ctx)
		rights.TakeAll()
		takes(ctx)
		return nil
	}
	for name, way := range open.ways() {
		if name == "MCP" {
			continue
		}
		rights.TakeAll()
		giveAll(rights)
		rights.Asked()
		steps = nil
		books := booksv1.NewBooksServiceClient(way)
		if name == "memory" {
			books = open.toBooks
		}
		heard, err := books.WatchReturns(open.by(t, "anna"), &booksv1.WatchReturnsRequest{})
		if err != nil {
			t.Fatal(err)
		}
		for err == nil {
			_, err = heard.Receive()
		}
		if !errors.Is(err, io.EOF) {
			t.Errorf("%s: it says %v", name, err)
		}
		_ = heard.Close()
		if expected := []step{{"ok", 1}, {"ok", 1}, {"ok", 1}, {mayNot, 1}}; !slices.Equal(steps, expected) {
			t.Errorf("%s: it went %v", name, steps)
		}
	}
}

// The logic may keep the context of a call for work that goes on after it. The pass is not kept with it.
func TestThePassEndsWithTheCall(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension)
	kept := make(chan context.Context, 1)
	// The neighbour has the pass of its caller, and keeps its context too.
	open.takes = func(ctx context.Context) error {
		kept <- context.WithoutCancel(ctx)
		return nil
	}
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	after := <-kept
	rights.Asked()
	expect(t, "after the call", open.read(after), "ok")
	expect(t, "and again", open.read(after), "ok")
	if came := rights.Asked(); len(came) != 2 {
		t.Errorf("after the call it was asked %d times", len(came))
	}
	rights.TakeAll()
	expect(t, "without the permission", open.read(after), mayNot)
}

// Those who wait for an answer hear the same error, and nobody keeps it.
func TestAnErrorIsNotKept(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	giveAll(rights)
	open := chained(t, extension)
	rights.AnswerWith(func(writer http.ResponseWriter, _ *http.Request) { writer.WriteHeader(http.StatusInternalServerError) })
	expect(t, "nobody can say it", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)

	var came atomic.Int32
	lists := open.listing(t, func(ctx context.Context) error {
		rights.AnswerWith(func(writer http.ResponseWriter, _ *http.Request) {
			came.Add(1)
			time.Sleep(200 * time.Millisecond)
			writer.WriteHeader(http.StatusInternalServerError)
		})
		var all sync.WaitGroup
		for range 20 {
			all.Go(func() { expect(t, "while nobody can say it", open.read(ctx), nobodySay) })
		}
		all.Wait()
		rights.AnswerWith(nil)
		expect(t, "as soon as somebody can", open.read(ctx), "ok")
		return nil
	})
	expect(t, "", lists(open.by(t, "anna")), "ok")
	if came := came.Load(); came > 5 {
		t.Errorf("for 20 calls at once it was asked %d times", came)
	}
}

// Whoever asks may hang up, and the others want to know it all the same.
func TestWhoeverAsksMayHangUp(t *testing.T) {
	t.Parallel()
	var (
		times atomic.Int32
		came  = make(chan struct{})
	)
	open := chained(t, authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
		switch {
		case asked.Caller.ID == "breaks":
			panic("the directory is broken")
		case times.Add(1) == 1:
			close(came)
			<-ctx.Done()
			return nil, ctx.Err()
		}
		return asked.Permissions, nil
	}))
	lists := open.listing(t, func(ctx context.Context) error {
		first, hangsUp := context.WithCancel(ctx)
		var all sync.WaitGroup
		all.Go(func() {
			if err := open.read(first); connect.CodeOf(err) != connect.CodeCanceled {
				t.Errorf("whoever hung up hears %v", err)
			}
		})
		<-came
		for range 10 {
			all.Go(func() { expect(t, "who waited for it", open.read(ctx), "ok") })
		}
		time.Sleep(50 * time.Millisecond)
		hangsUp()
		all.Wait()
		return nil
	})
	expect(t, "", lists(open.by(t, "anna")), "ok")
	if times := times.Load(); times != 2 {
		t.Errorf("it was asked %d times", times)
	}
	// Nor does anybody wait for ever for one that has broken.
	breaks := open.listing(t, func(ctx context.Context) error { return many(ctx, open.read) })
	if said := says(breaks(open.by(t, "breaks"))); !strings.HasPrefix(said, "internal: ") {
		t.Errorf("when it breaks they hear %s", said)
	}
}

// Whoever decides may ask a neighbour, which needs a permission of its own. It is asked for that one alone, else it would
// ask the neighbour again for the others, and so on.
func TestWhoeverDecidesMayAskANeighbour(t *testing.T) {
	t.Parallel()
	var (
		open  *chain
		mu    sync.Mutex
		heard []string
	)
	extension := authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) (has []string, err error) {
		mu.Lock()
		heard = append(heard, strings.Join(asked.Permissions, " "))
		mu.Unlock()
		for _, one := range asked.Permissions {
			switch one {
			case "loans.lend":
				// This one calls the books itself, and goes on with it after its answer has begun.
				err = open.hear(ctx)
			case "books.hear":
				err = open.take(ctx)
			case "copies.take":
				err = open.read(ctx)
			}
			if err != nil {
				return nil, err
			}
			has = append(has, one)
		}
		return has, nil
	})
	open = chained(t, extension)
	open.watches = func(ctx context.Context, says func() error) error {
		if err := says(); err != nil {
			return err
		}
		return open.take(ctx)
	}
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if heard[0] != strings.Join(ofTheChain, " ") {
		t.Errorf("first it was asked for %s", heard[0])
	}
	if slices.ContainsFunc(heard[1:], func(one string) bool { return strings.Contains(one, " ") }) {
		t.Errorf("for a neighbour that it asks it was asked for many again, %d times in all", len(heard))
	}
}

// It asks the neighbour in the name of whoever calls, wherever the call comes from, and in that of the program when it says
// so.
func TestWhoeverDecidesAsksANeighbourInTheNameOfWhoeverCalls(t *testing.T) {
	t.Parallel()
	for _, who := range []string{"anna", "nightly"} {
		var (
			open  *chain
			own   *auth.OwnToken
			mu    sync.Mutex
			heard []string
		)
		extension := authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
			mu.Lock()
			heard = append(heard, asked.Caller.ID+": "+strings.Join(asked.Permissions, " "))
			mu.Unlock()
			if len(asked.Permissions) == 1 {
				return asked.Permissions, nil
			}
			if who == "nightly" {
				ctx = own.During(ctx)
			}
			return asked.Permissions, open.take(ctx)
		})
		open = chained(t, extension)
		open.issuer.Know("nightly", "secret", key(), time.Hour)
		own = auth.NewOwnToken(open.issuer.URL, "nightly", "secret")
		open.lends = does
		asked := func(how string, more ...string) {
			mu.Lock()
			defer mu.Unlock()
			all := strings.Join(append(slices.Clone(ofTheChain), more...), " ")
			expected := []string{"anna: " + all, who + ": copies.take", who + ": books.read"}
			if !slices.Equal(heard, expected) {
				t.Errorf("%s: it was asked %q", how, heard)
			}
			heard = nil
		}
		for way, client := range open.ways() {
			expect(t, way, open.lend(t, client, "anna", "dracula"), "ok")
			asked(way)
		}
		lists := open.listing(t, open.take)
		expect(t, "a component", lists(open.by(t, "anna")), "ok")
		// Its contract is here too.
		asked("a component", "orders.decide")
	}
}

// Two neighbours wait for the same answer, and the first has little time. That is its own trouble.
func TestOneWhoIsInAHurryDoesNotHurryTheOthers(t *testing.T) {
	t.Parallel()
	var open *chain
	open = chained(t, authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
		if len(asked.Permissions) == 1 {
			return asked.Permissions, nil
		}
		return asked.Permissions, open.take(ctx)
	}))
	came := make(chan struct{}, 2)
	open.takes = func(ctx context.Context) error {
		came <- struct{}{}
		select {
		case <-time.After(time.Second):
			return nil
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	lists := open.listing(t, func(ctx context.Context) error {
		var all sync.WaitGroup
		defer all.Wait()
		all.Go(func() {
			hurries, end := context.WithTimeout(ctx, 200*time.Millisecond)
			defer end()
			if err := open.read(hurries); connect.CodeOf(err) != connect.CodeDeadlineExceeded {
				t.Errorf("whoever is in a hurry hears %v", err)
			}
		})
		<-came
		return open.read(ctx)
	})
	expect(t, "whoever has time", lists(open.by(t, "anna")), "ok")
}

// Nobody waits longer for them, so the neighbour would work for an answer that no one hears.
func TestANeighbourThatWhoeverDecidesAsksHasNoLongerThanThey(t *testing.T) {
	t.Parallel()
	var open *chain
	open = chained(t, authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
		if len(asked.Permissions) == 1 {
			return asked.Permissions, nil
		}
		return asked.Permissions, open.read(ctx)
	}))
	open.lends = does
	heard := make(chan time.Duration, 10)
	open.reads = func(ctx context.Context) error {
		until, _ := ctx.Deadline()
		heard <- time.Until(until)
		return nil
	}
	for how, way := range open.ways() {
		expect(t, how, open.lend(t, way, "anna", "dracula"), "ok")
		if has := <-heard; has > 3*time.Second {
			t.Errorf("%s: the neighbour has %v", how, has)
		}
	}
}

// saysOf answers a list, and each question of it with these words, and by itself with a yes.
func saysOf(words func(permission string) string) http.HandlerFunc {
	return func(writer http.ResponseWriter, request *http.Request) {
		// The body has been read, and is not needed: a list has the permissions in their order.
		if request.URL.Path == "/access/v1/evaluation" {
			_, _ = io.WriteString(writer, `{"decision":true}`)
			return
		}
		said := make([]string, 0, len(ofTheChain))
		for _, one := range ofTheChain {
			said = append(said, words(one))
		}
		_, _ = io.WriteString(writer, `{"evaluations":[`+strings.Join(said, ",")+`]}`)
	}
}

// One permission that whoever decides does not know, or cannot answer, is the trouble of its method alone.
func TestOnePermissionWithoutAnAnswer(t *testing.T) {
	t.Parallel()
	for what, none := range map[string]string{
		"an error":   `{"decision":false,"context":{"error":{"status":400,"message":"relation not found"}}}`,
		"a yes":      `{"decision":true,"context":{"error":{"status":500,"message":"no database"}}}`,
		"no word":    `{}`,
		"null of it": `{"decision":null}`,
	} {
		extension, rights := asked(t)
		rights.AnswerWith(saysOf(func(permission string) string {
			if permission == "copies.take" {
				return none
			}
			return `{"decision":true,"context":{"error":null}}`
		}))
		open := chained(t, extension)
		open.lends = func(ctx context.Context) error {
			expect(t, what, open.take(ctx), nobodySay)
			expect(t, what+", and again", open.take(ctx), nobodySay)
			expect(t, what+", another one", open.read(ctx), "ok")
			return nil
		}
		expect(t, what, open.lend(t, open.nearby, "anna", "dracula"), "ok")
		if came := rights.Asked(); len(came) != 3 {
			t.Errorf("%s: it was asked %d times", what, len(came))
		}
	}
}

// Not everybody who decides takes a list, or one that is so long, or one with a permission that they do not know. Then
// those are asked for that are needed, each once for a call.
func TestWhoeverTakesNoList(t *testing.T) {
	t.Parallel()
	for _, status := range []int{400, 403, 404, 405, 410, 413, 414, 415, 422, 501} {
		extension, rights := asked(t)
		rights.AnswerWith(func(writer http.ResponseWriter, request *http.Request) {
			if request.URL.Path == "/access/v1/evaluations" {
				http.Error(writer, "51 checks, the maximum allowed is 50", status)
				return
			}
			_, _ = io.WriteString(writer, `{"decision":true}`)
		})
		open := chained(t, extension)
		open.lends = func(ctx context.Context) error {
			// Of those who wait together each may need to know something else.
			var which atomic.Int32
			return many(ctx, func(ctx context.Context) error {
				if which.Add(1)%2 == 0 {
					return open.read(ctx)
				}
				return open.take(ctx)
			})
		}
		for call, lists := range []int{1, 0} {
			expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
			came := rights.Asked()
			paths := map[string]int{}
			for _, one := range came {
				paths[one.Path]++
			}
			// It is not tried again at every call.
			if paths["/access/v1/evaluations"] != lists || paths["/access/v1/evaluation"] != 3 {
				t.Errorf("%d, call %d: it was asked at %v", status, call, paths)
			}
		}
		// The same holds for a list of MCP.
		open2 := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
			proto.SetExtension(list, authzv1.E_ToSee, authzv1.ToSee_builder{Needs: new("loans.list")}.Build())
		})
		if finds := open2.finds(t, open2.token("anna")); finds != "LendBook ListLoans ReturnBook +words" {
			t.Errorf("%d: an agent finds %s", status, finds)
		}
	}
}

// An answer that says nothing of the question is none, and nobody asks for each by itself.
func TestWhoeverIsBusyIsNotAskedMore(t *testing.T) {
	t.Parallel()
	for _, status := range []int{401, 408, 429, 500, 503} {
		extension, rights := asked(t)
		rights.AnswerWith(func(writer http.ResponseWriter, _ *http.Request) { writer.WriteHeader(status) })
		open := chained(t, extension)
		for range 2 {
			expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
			if came := rights.Asked(); len(came) != 1 || came[0].Path != "/access/v1/evaluations" {
				t.Errorf("%d: it was asked %v", status, came)
			}
		}
	}
}
