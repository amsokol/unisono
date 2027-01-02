package authz_test

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/auth/go/authtest"
	"github.com/amsokol/unisono/extensions/authz/go/authz"
	"github.com/amsokol/unisono/extensions/authz/go/authztest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	authzv1 "github.com/amsokol/unisono/library/go/generated/unisono/authz/v1"
	"github.com/amsokol/unisono/library/go/unisono"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// A key is slow to make, so all tests share one.
var key = sync.OnceValue(func() *authtest.Key { return authtest.NewKey("current") })

var (
	library = authz.Thing{Type: "application", ID: "library"}
	dracula = authz.Thing{Type: "book", ID: "dracula"}
)

// keeps carries out the option of the journal by doing nothing.
type keeps struct{ unisono.BaseExtension }

func (keeps) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled}
}

// desk counts what comes to the logic.
type desk struct {
	loansv1.UnimplementedLoansServiceHandler

	worked *atomic.Int32
}

func (d desk) LendBook(_ context.Context, request *loansv1.LendBookRequest) (*loansv1.LendBookResponse, error) {
	d.worked.Add(1)
	loan := loansv1.Loan_builder{BookId: new(request.GetBookId()), Title: new("Dracula"), Due: &timestamppb.Timestamp{Seconds: 1}}.Build()
	return loansv1.LendBookResponse_builder{Loan: loan}.Build(), nil
}

func (d desk) ListLoans(context.Context, *loansv1.ListLoansRequest) (*loansv1.ListLoansResponse, error) {
	d.worked.Add(1)
	return &loansv1.ListLoansResponse{}, nil
}

// open is a program with the loans.
type open struct {
	issuer  *authtest.Issuer
	worked  atomic.Int32
	address string
	nearby  *connect.Client
	library *unisono.Program
}

// contract gives that of the loans, with another word on what its methods need: the one that lends a book, and the one
// that lists the loans, with which the others agree.
func contract(t *testing.T, change func(lend, list *descriptorpb.MethodOptions)) unisono.Contract {
	t.Helper()
	return changed(t, loansv1.UnisonoContract(), func(file *descriptorpb.FileDescriptorProto) {
		if change == nil {
			return
		}
		options := make(map[string]*descriptorpb.MethodOptions)
		for _, method := range file.GetService()[0].GetMethod() {
			options[method.GetName()] = method.GetOptions()
		}
		list := options["ListLoans"]
		change(options["LendBook"], list)
		other := options["ReturnBook"]
		for _, option := range []protoreflect.ExtensionType{authv1.E_Callers, authzv1.E_ToCall, authzv1.E_ToSee} {
			proto.ClearExtension(other, option)
			if proto.HasExtension(list, option) {
				proto.SetExtension(other, option, proto.GetExtension(list, option))
			}
		}
	})
}

// changed gives a contract after a change of each of its files.
func changed(t *testing.T, given unisono.Contract, change func(*descriptorpb.FileDescriptorProto)) unisono.Contract {
	t.Helper()
	files := make([]protoreflect.FileDescriptor, 0, len(given.Files))
	for _, file := range given.Files {
		described := protodesc.ToFileDescriptorProto(file)
		change(described)
		file, err := protodesc.NewFile(described, protoregistry.GlobalFiles)
		if err != nil {
			t.Fatal(err)
		}
		files = append(files, file)
	}
	given.Files = files
	return given
}

// books gives the contract of the books, which itself says nothing of permissions, after a change of each method.
func books(t *testing.T, change func(name string, options *descriptorpb.MethodOptions)) unisono.Contract {
	t.Helper()
	given := booksv1.UnisonoContract()
	for _, option := range loansv1.UnisonoContract().Options {
		if option.Name.Parent() == "unisono.authz.v1" {
			given.Options = append(slices.Clone(given.Options), option)
		}
	}
	return changed(t, given, func(file *descriptorpb.FileDescriptorProto) {
		for _, service := range file.GetService() {
			for _, method := range service.GetMethod() {
				change(method.GetName(), method.GetOptions())
			}
		}
	})
}

func allSee() *authzv1.ToSee { return authzv1.ToSee_builder{NeedsNothing: new(true)}.Build() }

func needs(name string) *authzv1.ToCall { return authzv1.ToCall_builder{Needs: &name}.Build() }

// program makes one with the sign-in and these rights. What stands between the two is told after them.
func (o *open) program(t *testing.T, rights *authz.Authz, contracts []unisono.Contract, between ...unisono.Extension) (*unisono.Program, error) {
	t.Helper()
	if o.issuer == nil {
		o.issuer = authtest.Start(t, "library", "an-agent")
		o.issuer.Publish(key().Published())
	}
	signIn, err := auth.New(auth.Settings{Issuer: o.issuer.URL, Audience: "library", MCPAddress: "https://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	extensions := append([]unisono.Extension{unisono.LogCalls(), signIn, keeps{}, unisono.InputCheck()}, between...)
	return unisono.NewProgram("library", "0.0.0", contracts, append(extensions, rights))
}

// opened starts a program in which this one says who may do what.
func opened(t *testing.T, rights *authz.Authz, change func(lend, list *descriptorpb.MethodOptions)) *open {
	t.Helper()
	open := &open{}
	open.start(t, contract(t, change), rights, func(server *connect.Server) {
		loansv1.RegisterLoansServiceHandler(server, desk{worked: &open.worked})
	})
	return open
}

func (o *open) start(t *testing.T, contract unisono.Contract, rights *authz.Authz, services func(*connect.Server)) {
	t.Helper()
	program, err := o.program(t, rights, []unisono.Contract{contract})
	if err != nil {
		t.Fatal(err)
	}
	component, err := program.Component(services)
	if err != nil {
		t.Fatal(err)
	}
	o.opens(t, program, component)
}

// opens lets everybody reach this component, and others beside it.
func (o *open) opens(t *testing.T, program *unisono.Program, component *unisono.Component, others ...*unisono.Component) {
	t.Helper()
	o.nearby, o.library = program.Nearby(component), program
	routes, err := program.Open(append(others, component)...)
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewUnstartedServer(routes)
	server.Config.Protocols = &http.Protocols{}
	server.Config.Protocols.SetHTTP1(true)
	server.Config.Protocols.SetUnencryptedHTTP2(true)
	server.Start()
	t.Cleanup(server.Close)
	o.address = server.URL
}

// asked gives an extension that asks somebody made up, and that one.
func asked(t *testing.T) (*authz.Authz, *authztest.Rights) {
	t.Helper()
	rights := authztest.Start(t)
	extension, err := authz.New(authz.Settings{Address: rights.URL, Everything: library})
	if err != nil {
		t.Fatal(err)
	}
	return extension, rights
}

func (o *open) token(person string) string {
	claims := o.issuer.Claims()
	claims["sub"] = person
	// What no log may hold.
	claims["email"] = person + "@library.test"
	return "Bearer " + key().Sign(claims)
}

// ways gives a client for each protocol, and one through memory.
func (o *open) ways() map[string]*connect.Client {
	newer := &http.Client{Transport: &http.Transport{Protocols: &http.Protocols{}}}
	newer.Transport.(*http.Transport).Protocols.SetUnencryptedHTTP2(true)
	return map[string]*connect.Client{
		"Connect":  connect.NewClient(connecthttp.NewTransport(http.DefaultClient, o.address)),
		"JSON":     connect.NewClient(connecthttp.NewTransport(http.DefaultClient, o.address, connecthttp.WithProtoJSON())),
		"gRPC":     connect.NewClient(connecthttp.NewTransport(newer, o.address, connecthttp.WithGRPC())),
		"gRPC-Web": connect.NewClient(connecthttp.NewTransport(http.DefaultClient, o.address, connecthttp.WithGRPCWeb())),
		"MCP":      connect.NewClient(connectmcp.NewTransport(http.DefaultClient, o.address+"/mcp")),
		"memory":   o.nearby,
	}
}

func (o *open) by(t *testing.T, person string) context.Context {
	t.Helper()
	ctx, call := connect.NewClientContext(t.Context())
	call.RequestHeader().Set("Authorization", o.token(person))
	return ctx
}

func (o *open) lend(t *testing.T, way *connect.Client, person, id string) error {
	t.Helper()
	_, err := loansv1.NewLoansServiceClient(way).LendBook(o.by(t, person), loansv1.LendBookRequest_builder{BookId: &id}.Build())
	return err
}

func (o *open) list(t *testing.T, way *connect.Client, person string) error {
	t.Helper()
	_, err := loansv1.NewLoansServiceClient(way).ListLoans(o.by(t, person), &loansv1.ListLoansRequest{})
	return err
}

const (
	mayNot    = "permission_denied: Whoever calls may not do this."
	nobodySay = "unavailable: Nobody can say now whether whoever calls may do this, so nothing was done. Try again later."
)

func says(err error) string {
	if said, is := errors.AsType[*connect.Error](err); is {
		return said.Code().String() + ": " + said.Message()
	}
	if err != nil {
		return err.Error()
	}
	return "ok"
}

func expect(t *testing.T, where string, err error, expected string) {
	t.Helper()
	if said := says(err); said != expected {
		t.Errorf("%s: it says %q and not %q", where, said, expected)
	}
}

func TestWhoeverMayNotIsRefusedBeforeTheWork(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.lend", dracula)
	// It is for another thing, or for another person.
	rights.Give("boris", "loans.lend", library)
	rights.Give("boris", "loans.see", dracula)
	open := opened(t, extension, nil)
	for way, client := range open.ways() {
		expect(t, way, open.lend(t, client, "anna", "dracula"), "ok")
		if worked := open.worked.Swap(0); worked != 1 {
			t.Errorf("%s: the work was done %d times", way, worked)
		}
		expect(t, way+", another book", open.lend(t, client, "anna", "emma"), mayNot)
		expect(t, way+", another person", open.lend(t, client, "boris", "dracula"), mayNot)
		if worked := open.worked.Swap(0); worked != 0 {
			t.Errorf("%s: the work was done %d times for those who may not", way, worked)
		}
		// Whoever has signed in may do this, and nobody is asked.
		rights.Asked()
		expect(t, way+", what needs nothing", open.list(t, client, "boris"), "ok")
		if asked := rights.Asked(); len(asked) != 0 {
			t.Errorf("%s: it was asked %v", way, asked)
		}
		open.worked.Store(0)
	}
	rights.GiveAll()
	expect(t, "everybody", open.lend(t, open.nearby, "boris", "emma"), "ok")
	rights.TakeAll()
	expect(t, "a permission that was taken away", open.lend(t, open.nearby, "anna", "dracula"), mayNot)
}

// same compares two texts of JSON.
func same(t *testing.T, said, expected string) {
	t.Helper()
	var one, other bytes.Buffer
	for text, into := range map[string]*bytes.Buffer{said: &one, expected: &other} {
		var read any
		if err := json.Unmarshal([]byte(text), &read); err != nil {
			t.Fatalf("%s: %v", text, err)
		}
		if err := json.NewEncoder(into).Encode(read); err != nil {
			t.Fatal(err)
		}
	}
	if one.String() != other.String() {
		t.Errorf("it is\n%s\nand not\n%s", one.String(), other.String())
	}
}

func TestTheQuestionIsThatOfAuthZEN(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	open := opened(t, extension, nil)
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), mayNot)
	asked := rights.Asked()
	if len(asked) != 1 || asked[0].Path != "/access/v1/evaluation" {
		t.Fatalf("it was asked %v", asked)
	}
	same(t, asked[0].Body, `{
		"subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
		"action": {"name": "loans.lend", "properties": {"to": "call"}},
		"resource": {"type": "book", "id": "dracula"}
	}`)
	header := asked[0].Header
	if number := header.Get("X-Request-ID"); len(number) != 32 || header.Get("Authorization") != "" {
		t.Errorf("with it came %v", header)
	}
}

// asksMCP sends a message to the address of MCP, as a stranger when the token is empty.
func asksMCP(t *testing.T, address, token, method, params string) (int, string) {
	t.Helper()
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address+"/mcp",
		strings.NewReader(`{"jsonrpc":"2.0","id":1,"method":"`+method+`","params":`+params+`}`))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Accept", "application/json, text/event-stream")
	request.Header.Set("Content-Type", "application/json")
	if strings.HasPrefix(method, "events/") {
		// Only the newest MCP has them.
		request.Header.Set("Mcp-Protocol-Version", "2026-07-28")
		request.Header.Set("Mcp-Method", method)
		if method == "events/poll" {
			request.Header.Set("Mcp-Name", "order.decided")
		}
	}
	if token != "" {
		request.Header.Set("Authorization", token)
	}
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = answer.Body.Close() }()
	text, err := io.ReadAll(answer.Body)
	if err != nil {
		t.Fatal(err)
	}
	return answer.StatusCode, string(text)
}

// finds gives the names of the tools that somebody finds, and "+words" when they read what the service is about.
func (o *open) finds(t *testing.T, token string) string {
	t.Helper()
	var list struct {
		Result struct {
			Tools        []struct{ Name string }
			Instructions string
		}
	}
	const greeting = `{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1"}}`
	for method, params := range map[string]string{"tools/list": "{}", "initialize": greeting} {
		status, said := asksMCP(t, o.address, token, method, params)
		if status != http.StatusOK {
			return said
		}
		if err := json.Unmarshal([]byte(said), &list); err != nil {
			t.Fatalf("%s: %v", said, err)
		}
	}
	names := make([]string, 0, 2)
	for _, tool := range list.Result.Tools {
		names = append(names, tool.Name)
	}
	slices.Sort(names)
	if list.Result.Instructions != "" {
		names = append(names, "+words")
	}
	return strings.Join(names, " ")
}

// To see and to call are two rights, and each can be had without the other.
func TestToSeeAndToCallAreTwoRights(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.lend", dracula)
	rights.Give("anna", "loans.see", library)
	rights.Give("sees", "loans.see", library)
	rights.Give("calls", "loans.lend", dracula)
	open := opened(t, extension, nil)
	for person, expected := range map[string]struct{ finds, calls string }{
		"anna":    {"LendBook ListLoans ReturnBook +words", "ok"},
		"sees":    {"LendBook ListLoans ReturnBook +words", mayNot},
		"calls":   {"ListLoans ReturnBook +words", "ok"},
		"nothing": {"ListLoans ReturnBook +words", mayNot},
	} {
		if finds := open.finds(t, open.token(person)); finds != expected.finds {
			t.Errorf("%s finds %s", person, finds)
		}
		expect(t, person, open.lend(t, open.ways()["MCP"], person, "dracula"), expected.calls)
	}
}

// Nothing is told of a service of which somebody finds nothing.
func TestWhoFindsNothingReadsNothing(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.list", library)
	open := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
		proto.SetExtension(list, authzv1.E_ToCall, needs("loans.list"))
	})
	for person, expected := range map[string]string{"anna": "ListLoans ReturnBook +words", "boris": ""} {
		if finds := open.finds(t, open.token(person)); finds != expected {
			t.Errorf("%s finds %q", person, finds)
		}
	}
}

func TestAPermissionForEverything(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.lend", library)
	open := opened(t, extension, func(lend, list *descriptorpb.MethodOptions) {
		proto.SetExtension(lend, authzv1.E_ToCall, needs("loans.lend"))
		proto.ClearExtension(lend, authzv1.E_ToSee)
		proto.SetExtension(list, authzv1.E_ToCall, needs("loans.lend"))
		proto.SetExtension(list, authzv1.E_ToSee, allSee())
	})
	for way, client := range open.ways() {
		expect(t, way, open.lend(t, client, "anna", "dracula"), "ok")
		expect(t, way+", somebody else", open.lend(t, client, "boris", "dracula"), mayNot)
	}
	// It is asked before the call is read.
	request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, open.address+"/library.loans.v1.LoansService/LendBook",
		strings.NewReader("this is no message"))
	if err != nil {
		t.Fatal(err)
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Authorization", open.token("boris"))
	answer, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	if err := answer.Body.Close(); err != nil || answer.StatusCode != http.StatusForbidden {
		t.Errorf("a call that nobody can read has the status %d", answer.StatusCode)
	}
	// What only reads can be asked with GET too.
	const read = "/library.loans.v1.LoansService/ListLoans?connect=v1&encoding=json&message=%7B%7D"
	for person, expected := range map[string]int{"anna": http.StatusOK, "boris": http.StatusForbidden} {
		request, err := http.NewRequestWithContext(t.Context(), http.MethodGet, open.address+read, http.NoBody)
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Authorization", open.token(person))
		answer, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		if err := answer.Body.Close(); err != nil || answer.StatusCode != expected {
			t.Errorf("with GET %s has the status %d", person, answer.StatusCode)
		}
	}
	// Whoever may call it finds it, unless whoever decides says that they may only call it: the question says that it
	// is to see.
	rights.GiveToCall("calls", "loans.lend", library)
	rights.GiveToSee("sees", "loans.lend", library)
	expect(t, "", open.lend(t, open.nearby, "calls", "dracula"), "ok")
	expect(t, "", open.lend(t, open.nearby, "sees", "dracula"), mayNot)
	if calls, sees := open.finds(t, open.token("calls")), open.finds(t, open.token("sees")); calls != "ListLoans ReturnBook +words" || sees != "LendBook ListLoans ReturnBook +words" {
		t.Errorf("who may only call finds %s, and who may only see %s", calls, sees)
	}
	rights.Asked()
	for person, expected := range map[string]string{"anna": "LendBook ListLoans ReturnBook +words", "boris": "ListLoans ReturnBook +words"} {
		if finds := open.finds(t, open.token(person)); finds != expected {
			t.Errorf("%s finds %s", person, finds)
		}
		for _, one := range rights.Asked() {
			same(t, one.Body, `{
				"subject": {"type": "user", "id": "`+person+`", "properties": {"client": "an-agent"}},
				"action": {"name": "loans.lend", "properties": {"to": "see"}},
				"resource": {"type": "application", "id": "library"}
			}`)
		}
	}
}

// A list is one question, however many permissions stand in it, and each of them once.
func TestAListIsAskedForAtOnce(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.list", library)
	open := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
		proto.SetExtension(list, authzv1.E_ToCall, needs("loans.list"))
	})
	const expected = `{
		"subject": {"type": "user", "id": "anna", "properties": {"client": "an-agent"}},
		"resource": {"type": "application", "id": "library"},
		"evaluations": [
			{"action": {"name": "loans.see", "properties": {"to": "see"}}},
			{"action": {"name": "loans.list", "properties": {"to": "see"}}}
		]
	}`
	if _, said := asksMCP(t, open.address, open.token("anna"), "tools/list", "{}"); strings.Contains(said, `"LendBook"`) || !strings.Contains(said, `"ListLoans"`) {
		t.Errorf("the list is %s", said)
	}
	came := rights.Asked()
	if len(came) != 1 || came[0].Path != "/access/v1/evaluations" {
		t.Fatalf("it was asked %v", came)
	}
	same(t, came[0].Body, expected)

	// Not everybody who decides knows that part of the standard.
	rights.OneByOne()
	if finds := open.finds(t, open.token("anna")); finds != "ListLoans ReturnBook +words" {
		t.Errorf("one by one she finds %s", finds)
	}

	both := func(lend, list *descriptorpb.MethodOptions) {
		proto.SetExtension(lend, authzv1.E_ToSee, authzv1.ToSee_builder{Needs: new("loans.list")}.Build())
		proto.SetExtension(list, authzv1.E_ToCall, needs("loans.list"))
	}
	extension, rights = asked(t)
	open = opened(t, extension, both)
	asksMCP(t, open.address, open.token("anna"), "tools/list", "{}")
	if came := rights.Asked(); len(came) != 1 || came[0].Path != "/access/v1/evaluation" {
		t.Errorf("for the same permission twice it was asked %v", came)
	}
}

// A stranger finds what needs no permission: so an agent has something by which it learns that it has to sign in.
func TestAStrangerHasNoPermission(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	open := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
		// The program has something for strangers, so they may ask for the list.
		proto.SetExtension(list, authv1.E_Callers, authv1.Callers_CALLERS_ANYONE)
		proto.ClearExtension(list, authzv1.E_ToCall)
	})
	if finds := open.finds(t, ""); finds != "ListLoans ReturnBook +words" {
		t.Errorf("a stranger finds %s", finds)
	}
	if asked := rights.Asked(); len(asked) != 0 {
		t.Errorf("it was asked %v", asked)
	}
}

func TestNoAnswerIsARefusal(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.lend", dracula)
	rights.Give("anna", "loans.see", library)
	open := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
		proto.SetExtension(list, authzv1.E_ToSee, authzv1.ToSee_builder{Needs: new("loans.list")}.Build())
	})
	with := func(status int, body string) http.HandlerFunc {
		return func(writer http.ResponseWriter, _ *http.Request) {
			writer.Header().Set("Content-Type", "application/json")
			writer.Header().Set("Location", "/elsewhere")
			writer.WriteHeader(status)
			_, _ = io.WriteString(writer, body)
		}
	}
	// After a refusal of the question those of the list are asked for one at a time.
	const yes, many = `{"decision":true}`, `{"decision":true,"evaluations":[{"decision":true},{"decision":true}]}`
	for what, instead := range map[string]http.HandlerFunc{
		"an error":                  with(http.StatusInternalServerError, yes),
		"a refusal of the question": with(http.StatusForbidden, yes),
		"a way elsewhere":           with(http.StatusFound, yes),
		"something else":            with(http.StatusAccepted, yes),
		"a page":                    with(http.StatusOK, "<html>"),
		"nothing":                   with(http.StatusOK, ""),
		"no decision":               with(http.StatusOK, `{}`),
		"no word":                   with(http.StatusOK, `{"decision":null,"evaluations":[{"decision":null},{}]}`),
		"another word":              with(http.StatusOK, `{"decision":"true","evaluations":[{"decision":"true"},{"decision":1}]}`),
		"another name":              with(http.StatusOK, `{"Decision":true,"evaluations":[{"Decision":true},{"DECISION":true}]}`),
		"two words":                 with(http.StatusOK, `{"decision":false,"decision":true,"evaluations":[{"decision":false,"decision":true},{"decision":true}]}`),
		"half of it":                with(http.StatusOK, yes[:12]),
		"too few":                   with(http.StatusOK, `{"evaluations":[{"decision":true}]}`),
		"too many":                  with(http.StatusOK, `{"evaluations":[{"decision":true},{"decision":true},{"decision":true}]}`),
	} {
		rights.AnswerWith(instead)
		expect(t, what, open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
		status, said := asksMCP(t, open.address, open.token("anna"), "tools/list", "{}")
		if status != http.StatusServiceUnavailable || strings.Contains(said, "LendBook") {
			t.Errorf("%s: the list is %d %s", what, status, said)
		}
	}
	rights.AnswerWith(with(http.StatusOK, yes))
	expect(t, "the control", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	rights.AnswerWith(with(http.StatusOK, many))
	if status, said := asksMCP(t, open.address, open.token("anna"), "tools/list", "{}"); status != http.StatusOK || !strings.Contains(said, "LendBook") {
		t.Errorf("the control: the list is %d %s", status, said)
	}
	if worked := open.worked.Load(); worked != 1 {
		t.Errorf("the work was done %d times", worked)
	}

	rights.AnswerWith(nil)
	rights.AnswerAfter(time.Minute)
	begun := time.Now()
	expect(t, "a late answer", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	if took := time.Since(begun); took > 20*time.Second {
		t.Errorf("it has waited %s", took)
	}

	gone := httptest.NewServer(http.NotFoundHandler())
	gone.Close()
	nobody, err := authz.New(authz.Settings{Address: gone.URL, Everything: library})
	if err != nil {
		t.Fatal(err)
	}
	open = opened(t, nobody, nil)
	expect(t, "nobody is there", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
}

// The program says to whoever decides who it is, and takes a new token when they refuse the old one.
func TestTheProgramSaysWhoItIs(t *testing.T) {
	t.Parallel()
	issuer := authtest.Start(t, "library", "an-agent")
	issuer.Publish(key().Published())
	issuer.Know("library", "a secret", key(), time.Hour)
	rights := authztest.Start(t)
	rights.Give("anna", "loans.lend", dracula)
	extension, err := authz.New(authz.Settings{
		Address: rights.URL, Everything: library, Own: auth.NewOwnToken(issuer.URL, "library", "a secret"),
	})
	if err != nil {
		t.Fatal(err)
	}
	open := opened(t, extension, nil)
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	asked := rights.Asked()
	if len(asked) != 1 || !strings.HasPrefix(asked[0].Header.Get("Authorization"), "Bearer ey") || asked[0].Header.Get("Authorization") == open.token("anna") {
		t.Fatalf("it was asked %v", asked)
	}
	refuses := func(writer http.ResponseWriter, _ *http.Request) {
		http.Error(writer, "who are you?", http.StatusUnauthorized)
	}
	rights.AnswerWith(refuses)
	// A token younger than a second is kept, as the issuer has nothing better.
	time.Sleep(1100 * time.Millisecond)
	expect(t, "a token that is refused", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	// Whoever sends back what they were sent gets it into no log.
	rights.AnswerWith(func(writer http.ResponseWriter, request *http.Request) {
		_, _ = io.WriteString(writer, `{"decision":true,"context":{"you":"`+request.Header.Get("Authorization")+`"}}`)
	})
	expect(t, "a token that comes back", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	rights.AnswerWith(nil)
	expect(t, "a new one", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if given := issuer.AskedForTokens(); given != 2 {
		t.Errorf("the issuer was asked for %d tokens", given)
	}
	issuer.KnowNobody()
	rights.AnswerWith(refuses)
	time.Sleep(1100 * time.Millisecond)
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	rights.AnswerWith(nil)
	rights.Asked()
	expect(t, "without a token", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	if asked := rights.Asked(); len(asked) != 0 {
		t.Errorf("without a token it was asked %v", asked)
	}
}

// The application may answer itself, and no contract is another one for it.
func TestTheApplicationDecidesItself(t *testing.T) {
	t.Parallel()
	var (
		mu    sync.Mutex
		heard []authz.Question
	)
	extension := authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
		mu.Lock()
		defer mu.Unlock()
		heard = append(heard, *asked)
		switch asked.Caller.ID {
		case "nobody knows":
			return asked.Permissions, errors.New("the directory is not there")
		case "breaks":
			panic("the directory is broken")
		case "anna":
			if asked.IsToSee || asked.On.ID == "dracula" {
				return asked.Permissions, ctx.Err()
			}
		}
		// It was not asked for this one.
		return []string{"loans.lend.all"}, ctx.Err()
	})
	open := opened(t, extension, nil)
	for way, client := range open.ways() {
		expect(t, way, open.lend(t, client, "anna", "dracula"), "ok")
		expect(t, way+", another book", open.lend(t, client, "anna", "emma"), mayNot)
		expect(t, way+", another person", open.lend(t, client, "boris", "dracula"), mayNot)
		expect(t, way+", an error", open.lend(t, client, "nobody knows", "dracula"), nobodySay)
		if said := says(open.lend(t, client, "breaks", "dracula")); !strings.HasPrefix(said, "internal: ") {
			t.Errorf("%s: a panic is %s", way, said)
		}
	}
	heard = nil
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if finds := open.finds(t, open.token("anna")); finds != "LendBook ListLoans ReturnBook +words" {
		t.Errorf("anna finds %s", finds)
	}
	if finds := open.finds(t, open.token("boris")); finds != "ListLoans ReturnBook +words" {
		t.Errorf("boris finds %s", finds)
	}
	first, second := heard[0], heard[1]
	if first.Caller.Client != "an-agent" || !slices.Equal(first.Permissions, []string{"loans.lend"}) || first.On != dracula || first.IsToSee {
		t.Errorf("to call it heard %+v", first)
	}
	if second.Caller.ID != "anna" || !slices.Equal(second.Permissions, []string{"loans.see"}) || second.On != (authz.Thing{}) || !second.IsToSee {
		t.Errorf("to see it heard %+v", second)
	}
}

// What somebody else has written may end with a yes that comes too late.
func TestAFunctionThatIsLateHasNotAnswered(t *testing.T) {
	t.Parallel()
	extension := func() *authz.Authz {
		return authz.By(authz.CallerAlone, func(ctx context.Context, asked *authz.Question) ([]string, error) {
			if asked.Caller.ID == "waits" {
				<-ctx.Done()
				return nil, ctx.Err()
			}
			// It does not look at its context.
			time.Sleep(4 * time.Second)
			return asked.Permissions, nil
		})
	}
	for name, open := range map[string]*open{
		"on a thing": opened(t, extension(), nil),
		"for everything": opened(t, extension(), func(lend, _ *descriptorpb.MethodOptions) {
			proto.SetExtension(lend, authzv1.E_ToCall, needs("loans.lend"))
		}),
	} {
		for _, person := range []string{"late", "waits"} {
			t.Run(name+", "+person, func(t *testing.T) {
				t.Parallel()
				begun := time.Now()
				var all sync.WaitGroup
				for way, client := range open.ways() {
					all.Go(func() { expect(t, way, open.lend(t, client, person, "dracula"), nobodySay) })
				}
				all.Go(func() {
					if status, said := asksMCP(t, open.address, open.token(person), "tools/list", "{}"); status != http.StatusServiceUnavailable {
						t.Errorf("the list is %s", said)
					}
				})
				all.Wait()
				if took := time.Since(begun); took > 15*time.Second || open.worked.Load() != 0 {
					t.Errorf("it took %v, and the work was done %d times", took, open.worked.Load())
				}
			})
		}
	}
}

// orders tells of no event.
type orders struct {
	booksv1.UnimplementedOrdersServiceHandler
}

func (orders) ListOrderDecisions(context.Context, *booksv1.ListOrderDecisionsRequest) (*booksv1.ListOrderDecisionsResponse, error) {
	return booksv1.ListOrderDecisionsResponse_builder{Mark: new("now")}.Build(), nil
}

// An event is found and heard of as a tool is.
func TestWhoeverMayNotHearOfAnEventDoesNotFindIt(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "orders.hear", library)
	contract := books(t, func(name string, options *descriptorpb.MethodOptions) {
		said := authzv1.ToCall_builder{NeedsNothing: new(true)}.Build()
		if name == "ListOrderDecisions" {
			said = needs("orders.hear")
		}
		proto.SetExtension(options, authzv1.E_ToCall, said)
	})
	open := &open{}
	open.start(t, contract, extension, func(server *connect.Server) { booksv1.RegisterOrdersServiceHandler(server, orders{}) })
	const (
		meta = `"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},` +
			`"io.modelcontextprotocol/clientInfo":{"name":"agent","version":"1"}}`
		subscribed = `{"name":"order.decided","arguments":{},"cursor":null,` + meta + `}`
	)
	for person, isGiven := range map[string]bool{"anna": true, "boris": false} {
		_, list := asksMCP(t, open.address, open.token(person), "events/list", "{"+meta+"}")
		_, heard := asksMCP(t, open.address, open.token(person), "events/poll", subscribed)
		_, tools := asksMCP(t, open.address, open.token(person), "tools/list", "{}")
		if strings.Contains(list, `"name":"order.decided"`) != isGiven || strings.Contains(heard, `"result"`) != isGiven || !strings.Contains(tools, `"OrderBook"`) {
			t.Errorf("%s finds the event %s\nhears %s\nand finds the tools %s", person, list, heard, tools)
		}
	}
}

// shelf says to whoever listens that one book has come back.
type shelf struct {
	booksv1.UnimplementedBooksServiceHandler
}

func (shelf) WatchReturns(ctx context.Context, _ *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	if err := to.Send(&booksv1.WatchReturnsResponse{}); err != nil {
		return err
	}
	<-ctx.Done()
	return ctx.Err()
}

// A stream is refused before it begins, as a call is.
func TestWhoeverMayNotHearOfABookHearsNothing(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "books.hear", library)
	rights.Give("letters", "books.hear", library)
	contract := books(t, func(name string, options *descriptorpb.MethodOptions) {
		said := authzv1.ToCall_builder{NeedsNothing: new(true)}.Build()
		if name == "WatchReturns" {
			proto.SetExtension(options, authv1.E_Callers, authv1.Callers_CALLERS_SIGNED_IN)
			said = needs("books.hear")
		}
		proto.SetExtension(options, authzv1.E_ToCall, said)
	})
	open := &open{}
	open.start(t, contract, extension, func(server *connect.Server) { booksv1.RegisterBooksServiceHandler(server, shelf{}) })
	question := &booksv1.WatchReturnsRequest{}
	hears := func(ctx context.Context, way *connect.Client) error {
		heard, err := booksv1.NewBooksServiceClient(way).WatchReturns(ctx, question)
		if err == nil {
			_, err = heard.Receive()
			_ = heard.Close()
		}
		return err
	}
	const nobody = "unauthenticated: The call needs a valid access token. Sign in and repeat it."
	for name, way := range open.ways() {
		if name == "MCP" {
			continue
		}
		expect(t, name+", anna", hears(open.by(t, "anna"), way), "ok")
		expect(t, name+", boris", hears(open.by(t, "boris"), way), mayNot)
		expect(t, name+", nobody", hears(t.Context(), way), nobody)
	}
	// The program itself subscribes with a token of its own.
	receive, heard := func(context.Context, *booksv1.WatchReturnsResponse) error { return nil }, booksv1.NewBooksServiceClient(open.nearby).WatchReturns
	for name, expected := range map[string]string{"letters": "ok", "stranger": mayNot} {
		open.issuer.Know(name, "secret", key(), time.Hour)
		itself := auth.NewOwnToken(open.issuer.URL, name, "secret").During(t.Context())
		expect(t, name, open.library.Subscribe(itself, heard, question, receive), expected)
	}
	expect(t, "without a token", open.library.Subscribe(t.Context(), heard, question, receive), nobody)
}

// There is a question for each call, so a connection for each would be many.
func TestConnectionsAreUsedAgain(t *testing.T) {
	t.Parallel()
	var made atomic.Int32
	server := httptest.NewUnstartedServer(http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		_, _ = io.WriteString(writer, `{"decision":true}`)
	}))
	server.Config.ConnState = func(_ net.Conn, state http.ConnState) {
		if state == http.StateNew {
			made.Add(1)
		}
	}
	server.Start()
	t.Cleanup(server.Close)
	extension, err := authz.New(authz.Settings{Address: server.URL, Everything: library})
	if err != nil {
		t.Fatal(err)
	}
	open := opened(t, extension, nil)
	const atOnce = 40
	var all sync.WaitGroup
	for range atOnce {
		all.Go(func() {
			for range 10 {
				if err := open.lend(t, open.nearby, "anna", "dracula"); err != nil {
					t.Error(err)
				}
			}
		})
	}
	all.Wait()
	if made := made.Load(); made > 2*atOnce {
		t.Errorf("%d callers with 10 calls each took %d connections", atOnce, made)
	}
}

// Whoever has hung up is not refused.
func TestWhoeverHasHungUpIsNotRefused(t *testing.T) {
	t.Parallel()
	came := make(chan struct{})
	extension := authz.By(authz.CallerAlone, func(ctx context.Context, _ *authz.Question) ([]string, error) {
		close(came)
		<-ctx.Done()
		return nil, ctx.Err()
	})
	open := opened(t, extension, func(lend, _ *descriptorpb.MethodOptions) {
		proto.SetExtension(lend, authzv1.E_ToCall, needs("loans.lend"))
	})
	ctx, hangUp := context.WithCancel(open.by(t, "anna"))
	go func() {
		<-came
		hangUp()
	}()
	_, err := loansv1.NewLoansServiceClient(open.nearby).LendBook(ctx, loansv1.LendBookRequest_builder{BookId: new("dracula")}.Build())
	if code := connect.CodeOf(err); code != connect.CodeCanceled {
		t.Errorf("it says %v", err)
	}
}

func TestWhatAContractMayNotSay(t *testing.T) {
	t.Parallel()
	// Of those that agree with the list it names the first.
	const lend, list = "/library.loans.v1.LoansService/LendBook: ", "/library.loans.v1.LoansService/ReturnBook: "
	on := func(kind, id string) *authzv1.ToCall {
		needs := needs("loans.lend")
		needs.SetOn(authzv1.Thing_builder{Type: &kind, Id: &id}.Build())
		return needs
	}
	toCall := func(said *authzv1.ToCall) func(lend, list *descriptorpb.MethodOptions) {
		return func(lend, _ *descriptorpb.MethodOptions) { proto.SetExtension(lend, authzv1.E_ToCall, said) }
	}
	for expected, change := range map[string]func(lend, list *descriptorpb.MethodOptions){
		list + "it does not say what whoever calls needs, and /library.loans.v1.LoansService/LendBook does: (unisono.authz.v1.to_call)": func(_, list *descriptorpb.MethodOptions) {
			proto.ClearExtension(list, authzv1.E_ToCall)
		},
		list + "it says what whoever calls needs, and /library.loans.v1.LoansService/LendBook does not: (unisono.authz.v1.to_call)": func(lend, _ *descriptorpb.MethodOptions) {
			proto.ClearExtension(lend, authzv1.E_ToCall)
			proto.ClearExtension(lend, authzv1.E_ToSee)
		},
		lend + "it names no permission: (unisono.authz.v1.to_call)": toCall(&authzv1.ToCall{}),
		lend + "it names no permission: (unisono.authz.v1.to_see)": func(lend, _ *descriptorpb.MethodOptions) {
			proto.SetExtension(lend, authzv1.E_ToSee, &authzv1.ToSee{})
		},
		lend + "it needs a permission and lets everybody in, also who has none": func(lend, _ *descriptorpb.MethodOptions) {
			proto.SetExtension(lend, authv1.E_Callers, authv1.Callers_CALLERS_ANYONE)
		},
		lend + "it says who sees it, and not what whoever calls needs: (unisono.authz.v1.to_call)": func(lend, _ *descriptorpb.MethodOptions) {
			proto.ClearExtension(lend, authzv1.E_ToCall)
		},
		lend + "it needs nothing, and says on what: (unisono.authz.v1.to_call)": toCall(authzv1.ToCall_builder{
			NeedsNothing: new(true), On: authzv1.Thing_builder{Type: new("book"), Id: new("book_id")}.Build(),
		}.Build()),
		lend + `it needs a permission on "book", and its input has no such text or whole number that always counts`: toCall(on("book", "book")),
		lend + "it needs a permission on a thing and does not say of which kind it is":                              toCall(on("", "book_id")),
		lend + "it needs a permission on one thing, and does not say who sees it: (unisono.authz.v1.to_see)": func(lend, _ *descriptorpb.MethodOptions) {
			proto.ClearExtension(lend, authzv1.E_ToSee)
		},
	} {
		open := &open{}
		extension, _ := asked(t)
		if _, err := open.program(t, extension, []unisono.Contract{contract(t, change)}); err == nil || err.Error() != expected {
			t.Errorf("it says %q and not %q", says(err), expected)
		}
	}
	event := books(t, func(name string, options *descriptorpb.MethodOptions) {
		if name == "ListOrderDecisions" {
			proto.SetExtension(options, authzv1.E_ToCall, on("order", "order_id"))
		}
	})
	// Somebody has begun to say it, so the others may have been forgotten.
	begun := contract(t, func(lend, list *descriptorpb.MethodOptions) {
		proto.ClearExtension(lend, authzv1.E_ToCall)
		proto.ClearExtension(lend, authzv1.E_ToSee)
		proto.SetExtension(list, authv1.E_Callers, authv1.Callers_CALLERS_ANYONE)
		proto.ClearExtension(list, authzv1.E_ToCall)
		proto.SetExtension(list, authzv1.E_ToSee, allSee())
	})
	for expected, contract := range map[string]unisono.Contract{
		"/library.books.v1.OrdersService/ListOrderDecisions: it needs a permission on one thing, and does not say who sees it: (unisono.authz.v1.to_see)": event,
		list + "it says what whoever calls needs, and /library.loans.v1.LoansService/LendBook does not: (unisono.authz.v1.to_call)":                       begun,
	} {
		extension, _ := asked(t)
		if _, err := (&open{}).program(t, extension, []unisono.Contract{contract}); err == nil || err.Error() != expected {
			t.Errorf("it says %q and not %q", says(err), expected)
		}
	}
	// A contract that says nothing at all has methods that need nothing.
	silent := func(lend, list *descriptorpb.MethodOptions) {
		for _, one := range []*descriptorpb.MethodOptions{lend, list} {
			proto.ClearExtension(one, authzv1.E_ToCall)
			proto.ClearExtension(one, authzv1.E_ToSee)
		}
	}
	extension, rights := asked(t)
	open := opened(t, extension, silent)
	expect(t, "a silent contract", open.lend(t, open.nearby, "anna", "dracula"), "ok")
	if finds := open.finds(t, open.token("anna")); finds != "LendBook ListLoans ReturnBook +words" || len(rights.Asked()) != 0 {
		t.Errorf("of a silent contract she finds %s", finds)
	}
}

func TestSettingsThatCannotBeUsed(t *testing.T) {
	t.Parallel()
	for _, address := range []string{
		"", "rights.example", "ftp://rights.example", "https://", "https://rights.example?a=b", "https://rights.example#a", "https://a:secret@rights.example",
	} {
		_, err := authz.New(authz.Settings{Address: address, Everything: library})
		if err == nil || strings.Contains(err.Error(), "secret") {
			t.Errorf("%q: %v", address, err)
		}
	}
	for _, everything := range []authz.Thing{{}, {Type: "application"}, {ID: "library"}} {
		if _, err := authz.New(authz.Settings{Address: "https://rights.example", Everything: everything}); err == nil {
			t.Errorf("%v is taken", everything)
		}
	}
	// Some have more behind one host.
	rights := authztest.Start(t)
	extension, err := authz.New(authz.Settings{Address: rights.URL + "/realms/library/", Everything: library})
	if err != nil {
		t.Fatal(err)
	}
	open := opened(t, extension, nil)
	expect(t, "", open.lend(t, open.nearby, "anna", "dracula"), nobodySay)
	if asked := rights.Asked(); len(asked) != 1 || asked[0].Path != "/realms/library/access/v1/evaluation" {
		t.Errorf("it was asked %v", asked)
	}
}

// Without the sign-in before it nobody would be known. Then nobody may do anything.
func TestNobodyIsKnownWithoutTheSignIn(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{loansv1.UnisonoContract()},
		[]unisono.Extension{lets{}, unisono.InputCheck(), extension})
	if err != nil {
		t.Fatal(err)
	}
	var worked atomic.Int32
	component, err := program.Component(func(server *connect.Server) {
		loansv1.RegisterLoansServiceHandler(server, desk{worked: &worked})
	})
	if err != nil {
		t.Fatal(err)
	}
	_, err = loansv1.NewLoansServiceClient(program.Nearby(component)).LendBook(t.Context(),
		loansv1.LendBookRequest_builder{BookId: new("dracula")}.Build())
	if connect.CodeOf(err) != connect.CodeInternal || worked.Load() != 0 || len(rights.Asked()) != 0 {
		t.Errorf("it says %v, and the work was done %d times", err, worked.Load())
	}
}

// lets carries out the options of the others by letting everybody in.
type lets struct{ unisono.BaseExtension }

func (lets) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}
}

// Whoever decides could take a question without a number for one about everything.
func TestACallThatNamesNoThingIsRefused(t *testing.T) {
	t.Parallel()
	extension, rights := asked(t)
	rights.Give("anna", "loans.lend", library)
	open := &open{}
	open.issuer = authtest.Start(t, "library", "an-agent")
	open.issuer.Publish(key().Published())
	signIn, err := auth.New(auth.Settings{Issuer: open.issuer.URL, Audience: "library", MCPAddress: "https://library.test/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	// Nobody looks at what comes in before.
	program, err := unisono.NewProgram("library", "0.0.0", []unisono.Contract{loansv1.UnisonoContract()},
		[]unisono.Extension{signIn, keeps{}, extension, unisono.InputCheck()})
	if err != nil {
		t.Fatal(err)
	}
	component, err := program.Component(func(server *connect.Server) {
		loansv1.RegisterLoansServiceHandler(server, desk{worked: &open.worked})
	})
	if err != nil {
		t.Fatal(err)
	}
	client := loansv1.NewLoansServiceClient(program.Nearby(component))
	for _, input := range []*loansv1.LendBookRequest{{}, loansv1.LendBookRequest_builder{BookId: new("")}.Build()} {
		_, err := client.LendBook(open.by(t, "anna"), input)
		expect(t, "", err, mayNot)
	}
	if asked := rights.Asked(); len(asked) != 0 {
		t.Errorf("it was asked %v", asked)
	}
}

// The log says why, and nothing of what was called with. It is the one of all, so this test runs alone.
func TestTheLogSaysWhy(t *testing.T) {
	var text safeText
	before := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&text, nil)))
	defer slog.SetDefault(before)
	extension, rights := asked(t)
	open := opened(t, extension, nil)
	for expected, instead := range map[string]http.HandlerFunc{
		`level=INFO msg=refused part=unisono/authz method=/library.loans.v1.LoansService/LendBook permission=loans.lend caller.id=anna caller.client=an-agent why="{\"reason_admin\":{\"403\":\"no reader\"}}"`: func(writer http.ResponseWriter, _ *http.Request) {
			_, _ = io.WriteString(writer, `{"decision":false,"context":{ "reason_admin": {"403":"no reader"} }}`)
		},
		`level=INFO msg=refused part=unisono/authz method=/library.loans.v1.LoansService/LendBook permission=loans.lend caller.id=anna caller.client=an-agent why=""`: nil,
		`level=WARN msg="nobody can say who may do this" part=unisono/authz method=/library.loans.v1.LoansService/LendBook permission=loans.lend caller.id=anna caller.client=an-agent why="` + rights.URL + `/access/v1/evaluation answered 500: the rights are away"`: func(writer http.ResponseWriter, _ *http.Request) {
			http.Error(writer, "the rights are away", http.StatusInternalServerError)
		},
	} {
		text.take()
		rights.AnswerWith(instead)
		if open.lend(t, open.nearby, "anna", "a-book-of-hers") == nil {
			t.Error("she got it")
		}
		if said := text.take(); !strings.Contains(said, expected) || strings.Contains(said, "a-book-of-hers") || strings.Contains(said, "@") {
			t.Errorf("the log says\n%s\nand not\n%s", said, expected)
		}
	}
}

// Else nobody could find out why an agent lacks a tool. One without a reason has no line.
func TestTheLogSaysWhyAToolIsNotShown(t *testing.T) {
	var text safeText
	before := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&text, nil)))
	defer slog.SetDefault(before)
	extension, rights := asked(t)
	open := opened(t, extension, func(_, list *descriptorpb.MethodOptions) {
		proto.SetExtension(list, authzv1.E_ToSee, authzv1.ToSee_builder{Needs: new("loans.list")}.Build())
	})
	rights.AnswerWith(func(writer http.ResponseWriter, _ *http.Request) {
		_, _ = io.WriteString(writer, `{"evaluations":[{"decision":false,"context":{"error":{"message":"no such permission"}}},{"decision":false}]}`)
	})
	text.take()
	asksMCP(t, open.address, open.token("anna"), "tools/list", "{}")
	const expected = `level=INFO msg="not shown" part=unisono/authz permission=loans.see caller.id=anna caller.client=an-agent why="{\"error\":{\"message\":\"no such permission\"}}"`
	if said := text.take(); !strings.Contains(said, expected) || strings.Contains(said, "loans.list") || strings.Contains(said, "@") {
		t.Errorf("the log says\n%s", said)
	}
	rights.AnswerWith(func(writer http.ResponseWriter, _ *http.Request) { writer.WriteHeader(http.StatusInternalServerError) })
	asksMCP(t, open.address, open.token("anna"), "tools/list", "{}")
	const nobody = `msg="nobody can say who may do this" part=unisono/authz permission="loans.see loans.list" caller.id=anna caller.client=an-agent why=`
	if said := text.take(); !strings.Contains(said, nobody) || strings.Contains(said, "@") {
		t.Errorf("the log says\n%s", said)
	}
}

type safeText struct {
	mu   sync.Mutex
	text bytes.Buffer
}

func (s *safeText) Write(more []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.text.Write(more)
}

func (s *safeText) take() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	defer s.text.Reset()
	return s.text.String()
}
