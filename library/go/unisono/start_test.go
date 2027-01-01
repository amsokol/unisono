package unisono_test

import (
	"errors"
	"os"
	"os/exec"
	"runtime"
	"slices"
	"strings"
	"testing"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/dynamicpb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	loansv1 "github.com/amsokol/unisono/example/loans/api/generated/go/library/loans/v1"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	authzv1 "github.com/amsokol/unisono/library/go/generated/unisono/authz/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// A program whose parts do not fit does not start.

const nobody = ", and no extension of the program carries it out"

// takes is an extension that says of some options that it carries them out, and does nothing.
type takes struct {
	unisono.BaseExtension

	options []protoreflect.ExtensionType
}

func (t takes) Options() []protoreflect.ExtensionType { return t.options }

var (
	limits  = unisono.InputCheck()
	signIn  = takes{options: []protoreflect.ExtensionType{authv1.E_Callers}}
	journal = takes{options: []protoreflect.ExtensionType{journalv1.E_Journaled}}
	rights  = takes{options: []protoreflect.ExtensionType{authzv1.E_ToCall, authzv1.E_ToSee}}
	all     = []unisono.Extension{journal, signIn, limits, rights}
	both    = []unisono.Contract{booksv1.UnisonoContract(), loansv1.UnisonoContract()}
)

// option is one of an extension that nobody has written.
func option(name string, number int32) protoreflect.ExtensionType {
	file := &descriptorpb.FileDescriptorProto{
		Name:       proto.String("journal.proto"),
		Package:    proto.String("library.journal.v1"),
		Dependency: []string{"google/protobuf/descriptor.proto"},
		Extension: []*descriptorpb.FieldDescriptorProto{{
			Name:     &name,
			Number:   &number,
			Type:     descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum(),
			Label:    descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL.Enum(),
			Extendee: proto.String(".google.protobuf.MethodOptions"),
		}},
	}
	return dynamicpb.NewExtensionType(made(file).Extensions().Get(0))
}

func made(file *descriptorpb.FileDescriptorProto) protoreflect.FileDescriptor {
	read, err := protodesc.NewFile(file, protoregistry.GlobalFiles)
	if err != nil {
		panic(err)
	}
	return read
}

func started(contracts []unisono.Contract, extensions ...unisono.Extension) (*unisono.Program, error) {
	return unisono.NewProgram("library", "0.0.0", contracts, extensions)
}

func library(t *testing.T, options ...unisono.Option) *unisono.Program {
	t.Helper()
	program, err := unisono.NewProgram("library", "0.0.0", both, all, options...)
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

func refused(t *testing.T, err error, expected string) {
	t.Helper()
	if err == nil || err.Error() != expected {
		t.Errorf("expected: %s\nsaid:     %v", expected, err)
	}
}

// changed gives the contract of the books after a change of its file.
func changed(change func(file *descriptorpb.FileDescriptorProto)) []unisono.Contract {
	return []unisono.Contract{changedIn("books", change)}
}

// changedIn gives it after a change of the file with this name.
func changedIn(name string, change func(file *descriptorpb.FileDescriptorProto)) unisono.Contract {
	contract := booksv1.UnisonoContract()
	files := make([]protoreflect.FileDescriptor, len(contract.Files))
	copy(files, contract.Files)
	for place, file := range files {
		if file.Path() == "library/books/v1/"+name+".proto" {
			written := protodesc.ToFileDescriptorProto(file)
			change(written)
			files[place] = made(written)
		}
	}
	contract.Files = files
	return contract
}

// placed adds a message that stands in a map of an answer, and nowhere else.
func placed(file *descriptorpb.FileDescriptorProto) *descriptorpb.DescriptorProto {
	field := func(name string, number int32, of string) *descriptorpb.FieldDescriptorProto {
		field := &descriptorpb.FieldDescriptorProto{Name: &name, Number: &number}
		field.Label = descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL.Enum()
		field.Type = descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum()
		if of != "" {
			field.Type, field.TypeName = descriptorpb.FieldDescriptorProto_TYPE_MESSAGE.Enum(), &of
		}
		return field
	}
	answer := file.MessageType[2]
	places := field("places", 2, ".library.books.v1.FindBooksResponse.PlacesEntry")
	places.Label = descriptorpb.FieldDescriptorProto_LABEL_REPEATED.Enum()
	answer.Field = append(answer.Field, places)
	answer.NestedType = append(answer.NestedType, &descriptorpb.DescriptorProto{
		Name:    proto.String("PlacesEntry"),
		Field:   []*descriptorpb.FieldDescriptorProto{field("key", 1, ""), field("value", 2, ".library.books.v1.Place")},
		Options: &descriptorpb.MessageOptions{MapEntry: proto.Bool(true)},
	})
	place := &descriptorpb.DescriptorProto{Name: proto.String("Place"), Options: &descriptorpb.MessageOptions{}}
	file.MessageType = append(file.MessageType, place)
	return place
}

func TestAnOptionThatNoExtensionCarriesOut(t *testing.T) {
	t.Parallel()
	if _, err := started(both, all...); err != nil {
		t.Fatalf("the control: nothing is missing: %v", err)
	}
	for option, without := range map[string][]unisono.Extension{
		"/library.books.v1.CopiesService/TakeCopy has the option library.journal.v1.journaled": {signIn, limits, rights},
		"/library.books.v1.BooksService/FindBooks has the option unisono.auth.v1.callers":      {journal, limits, rights},
		"/library.loans.v1.LoansService/LendBook has the option unisono.authz.v1.to_call":      {journal, signIn, limits},
		"library.books.v1.FindBooksRequest.title has the option buf.validate.field":            {journal, signIn, rights},
	} {
		_, err := started(both, without...)
		refused(t, err, option+nobody)
	}
	// Of two that are missing it always names the same one.
	for range 20 {
		_, err := started([]unisono.Contract{loansv1.UnisonoContract()}, limits)
		refused(t, err, "/library.loans.v1.LoansService/LendBook has the option unisono.auth.v1.callers"+nobody)
	}
}

// Everybody takes the numbers for their options themselves, so two may have the same.
func TestAnOptionThatOnlyHasTheNumberOfAnother(t *testing.T) {
	t.Parallel()
	contract := booksv1.UnisonoContract()
	contract.Options = slices.Clone(contract.Options)
	for place, option := range contract.Options {
		if option.Name == "unisono.auth.v1.callers" {
			contract.Options[place].Name = "library.other.v1.shelf"
		}
	}
	_, err := started([]unisono.Contract{contract}, all...)
	refused(t, err, "/library.books.v1.BooksService/FindBooks has the option library.other.v1.shelf"+nobody)
}

// A program that needs both can have neither.
func TestTwoOptionsWithOneNumber(t *testing.T) {
	t.Parallel()
	_, err := started(both, journal, takes{options: []protoreflect.ExtensionType{option("shelf", 50200)}}, signIn, limits, rights)
	if expected := "two options cannot be told apart: "; err == nil || !strings.HasPrefix(err.Error(), expected) {
		t.Errorf("expected: %s\nsaid:     %v", expected, err)
	}
	// Two extensions may look after the same one.
	if _, err := started(both, journal, takes{options: []protoreflect.ExtensionType{journalv1.E_Journaled}}, signIn, limits, rights); err != nil {
		t.Error(err)
	}
}

// Whoever writes a contract may put an option anywhere, and nowhere does it say in silence what nobody
// does.
func TestAnOptionThatDoesNotStandOnAMethod(t *testing.T) {
	t.Parallel()
	unknown := protowire.AppendVarint(protowire.AppendTag(nil, 50999, protowire.VarintType), 1)
	for name, place := range map[string]func(file *descriptorpb.FileDescriptorProto) proto.Message{
		"library/books/v1/books.proto": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			return file.Options
		},
		"library.books.v1.BooksService": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			file.Service[0].Options = &descriptorpb.ServiceOptions{}
			return file.Service[0].Options
		},
		"library.books.v1.Book": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			file.MessageType[0].Options = &descriptorpb.MessageOptions{}
			return file.MessageType[0].Options
		},
		"library.books.v1.Book.author": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			return file.MessageType[0].Field[2].Options
		},
		"library.books.v1.Book.shelf": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			one := &descriptorpb.OneofDescriptorProto{Name: proto.String("shelf"), Options: &descriptorpb.OneofOptions{}}
			file.MessageType[0].OneofDecl = append(file.MessageType[0].OneofDecl, one)
			file.MessageType[0].Field[4].OneofIndex = proto.Int32(0)
			file.MessageType[0].Field[4].Options = nil
			return one.Options
		},
		"library.books.v1.Place": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			return placed(file).Options
		},
		"library.books.v1.Genre": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			file.EnumType[0].Options = &descriptorpb.EnumOptions{}
			return file.EnumType[0].Options
		},
		"library.books.v1.Genre.GENRE_NOVEL": func(file *descriptorpb.FileDescriptorProto) proto.Message {
			file.EnumType[0].Value[1].Options = &descriptorpb.EnumValueOptions{}
			return file.EnumType[0].Value[1].Options
		},
	} {
		contracts := changed(func(file *descriptorpb.FileDescriptorProto) {
			place(file).ProtoReflect().SetUnknown(unknown)
		})
		_, err := started(contracts, all...)
		refused(t, err, name+" has the option 50999"+nobody)
	}
}

// saysWho is an extension that wants more of a contract.
type saysWho struct{ takes }

func (saysWho) Check(method *unisono.Method) error {
	if proto.GetExtension(method.Options(), authv1.E_Callers) == authv1.Callers_CALLERS_UNSPECIFIED {
		return errors.New("it does not say who may call it")
	}
	return nil
}

func TestAMethodOfWhichAnExtensionWantsMore(t *testing.T) {
	t.Parallel()
	if _, err := started(both, journal, saysWho{signIn}, limits, rights); err != nil {
		t.Fatalf("the control: every method says it: %v", err)
	}
	silent := changed(func(file *descriptorpb.FileDescriptorProto) { file.Service[1].Method[0].Options = nil })
	_, err := started(silent, journal, saysWho{signIn}, limits)
	refused(t, err, "/library.books.v1.CopiesService/TakeCopy: it does not say who may call it")
}

// Go reads the options of a contract when somebody first asks, and has only a number of one whose code comes
// later.
func TestAnOptionThatGoDidNotKnowInTime(t *testing.T) {
	t.Parallel()
	contracts := changed(func(file *descriptorpb.FileDescriptorProto) {
		for _, service := range file.Service {
			for _, method := range service.Method {
				written, err := proto.Marshal(method.Options)
				if err != nil {
					t.Fatal(err)
				}
				method.Options = &descriptorpb.MethodOptions{}
				if err := (proto.UnmarshalOptions{Resolver: &protoregistry.Types{}}).Unmarshal(written, method.Options); err != nil {
					t.Fatal(err)
				}
			}
		}
	})
	if _, err := started(contracts, journal, saysWho{signIn}, limits); err != nil {
		t.Error(err)
	}
	_, err := started(contracts, journal, limits)
	refused(t, err, "/library.books.v1.BooksService/FindBooks has the option unisono.auth.v1.callers"+nobody)
}

// An agent would find the tools of another contract, or none, and nobody would hear of it.
func TestAContractWithTheToolsOfAnotherOne(t *testing.T) {
	t.Parallel()
	oneMore := `"tools": [ { "_meta": { "io.github.amsokol.unisono/method": "/library.books.v1.Another/Ask" } },`
	for tools, said := range map[string]string{
		strings.Replace(booksv1.UnisonoContract().Tools, `"tools": [`, oneMore, 1): "its tools are not the methods that it marks: /library.books.v1.Another/Ask",
		loansv1.UnisonoContract().Tools:                                            "its tools are not the methods that it marks: /library.books.v1.BooksService/FindBooks",
		`{ "tools": [] }`:                                                          "its tools are not the methods that it marks: /library.books.v1.BooksService/FindBooks",
		"nothing":                                                                  "its tools: invalid character",
	} {
		mixed := booksv1.UnisonoContract()
		mixed.Tools = tools
		_, err := started([]unisono.Contract{mixed}, all...)
		if err == nil || !strings.HasPrefix(err.Error(), "a contract cannot be read: "+said) {
			t.Errorf("expected: %s\nsaid:     %v", said, err)
		}
	}
}

// An agent that has subscribed would wait for ever.
func TestAContractWithAnEventThatNobodyDescribes(t *testing.T) {
	t.Parallel()
	silent := booksv1.UnisonoContract()
	silent.Tools = strings.Replace(silent.Tools, `"events"`, `"others"`, 1)
	_, err := started([]unisono.Contract{silent}, all...)
	refused(t, err, "a contract cannot be read: its events are not the methods that it marks: "+
		"/library.books.v1.OrdersService/ListOrderDecisions")
}

// protovalidate tells of a rule that is wrong only when it checks a message, so the first call would
// find it.
func TestARuleThatIsWrong(t *testing.T) {
	t.Parallel()
	for message, place := range map[string]func(file *descriptorpb.FileDescriptorProto) *descriptorpb.DescriptorProto{
		// It is the input of a method, and stands in a list or in a map of an answer.
		"library.books.v1.GetBookRequest": func(file *descriptorpb.FileDescriptorProto) *descriptorpb.DescriptorProto {
			return file.MessageType[3]
		},
		"library.books.v1.Book": func(file *descriptorpb.FileDescriptorProto) *descriptorpb.DescriptorProto {
			return file.MessageType[0]
		},
		"library.books.v1.Place": placed,
	} {
		contracts := changed(func(file *descriptorpb.FileDescriptorProto) {
			options := &descriptorpb.MessageOptions{}
			proto.SetExtension(options, validate.E_Message, validate.MessageRules_builder{
				Cel: []*validate.Rule{validate.Rule_builder{
					Id: proto.String("wrong"), Expression: proto.String("this.nothing == 1"),
				}.Build()},
			}.Build())
			place(file).Options = options
		})
		_, err := started(contracts, all...)
		if expected := "a contract cannot be read: the rules of " + message + ": "; err == nil || !strings.HasPrefix(err.Error(), expected) {
			t.Errorf("expected: %s\nsaid:     %v", expected, err)
		}
	}
}

func TestAComponentWhoseContractTheProgramWasNotGiven(t *testing.T) {
	t.Parallel()
	program, err := started([]unisono.Contract{loansv1.UnisonoContract()}, all...)
	if err != nil {
		t.Fatal(err)
	}
	_, err = program.Component(logic{}.books)
	refused(t, err, "the program does not know the contract of library.books.v1.BooksService/FindBooks")
}

// Its extensions are not those of this program either.
func TestAComponentOfAnotherProgram(t *testing.T) {
	t.Parallel()
	lends, err := started([]unisono.Contract{loansv1.UnisonoContract()}, all...)
	if err != nil {
		t.Fatal(err)
	}
	_, err = lends.Open(component(t, library(t), logic{}.books))
	refused(t, err, "the program does not know the contract of library.books.v1.BooksService/FindBooks")
}

func TestTwoMethodsThatWouldBeOne(t *testing.T) {
	t.Parallel()
	program := library(t)
	readers, copies := component(t, program, logic{}.books), component(t, program, standIn{}.component)
	_, err := program.Open(readers, copies, readers)
	refused(t, err, "two components have the method /library.books.v1.BooksService/FindBooks")

	contracts := append([]unisono.Contract{booksv1.UnisonoContract()}, both...)
	twice, err := started(contracts, all...)
	if err != nil {
		t.Fatal(err)
	}
	_, err = twice.Open(component(t, twice, logic{}.books))
	refused(t, err, "two methods would be one tool of MCP: FindBooks")
}

func TestMCPAtAnAddressThatIsNoneOrThatAMethodHas(t *testing.T) {
	t.Parallel()
	program := library(t)
	for _, wrong := range []string{
		"", "/", "mcp", ".evil.test/mcp", "/..", "/mcp/../books", "/./mcp", "/mcp/", "//mcp", "/mcp//books",
		"/{mcp}", "/mcp?of=books", "/m cp", "GET /mcp",
	} {
		expected := `MCP needs an address of its own below that of the program, such as /mcp, and this is "` + wrong + `"`
		_, err := unisono.NewProgram("library", "0.0.0", both, all, unisono.WithMCPAt(wrong))
		refused(t, err, expected)
		// Behind the address of the neighbour it could even make that of somebody else.
		_, err = program.At("http://books.test", unisono.OverMCP(wrong))
		refused(t, err, expected)
	}
	ofAMethod := "/library.books.v1.BooksService/GetBook"
	there := library(t, unisono.WithMCPAt(ofAMethod))
	_, err := there.Open(component(t, there, logic{}.books))
	refused(t, err, `MCP needs an address of its own below that of the program, such as /mcp, and this is "`+ofAMethod+`"`)
}

func TestAnAddressAtWhichNoNeighbourIsReached(t *testing.T) {
	t.Parallel()
	program := library(t)
	for _, good := range []string{"http://books.test", "http://127.0.0.1:9001", "http://[::1]:9001/", "http://gateway.test/books", "https://books.test", "HTTPS://books.test:9001/books"} {
		if _, err := program.At(good); err != nil {
			t.Errorf("the control: %v", err)
		}
	}
	for _, wrong := range []string{
		"", "/books", "books.test:9001", "127.0.0.1:9001", "ftp://books.test", "http://", "http://:9001", "https://", "https://:9001",
		"http:books.test", "http://books test",
	} {
		_, err := program.At(wrong)
		refused(t, err, `a neighbour is reached at http://… or https://…, and this is "`+wrong+`"`)
	}
	// What nobody would send may be a secret, and the error may stand in a log.
	for wrong, told := range map[string]string{
		"http://anna:secret@books.test":        "…@books.test",
		"http://secret@books.test":             "…@books.test",
		"http://anna:secret@books test":        "…@books test",
		"http://anna:se%cret@books.test":       "…@books.test",
		"http://anna:secret#secret@books.test": "…@books.test",
		"http://anna:secret@secret@books.test": "…@books.test",
		"http://books.test?token=secret":       "http://books.test?…",
		"http://books.test/#secret":            "http://books.test/#…",
		"http://books.test?":                   "http://books.test?…",
		"http://books.test#":                   "http://books.test#…",
	} {
		_, err := program.At(wrong)
		refused(t, err, `a neighbour is reached at http://… or https://…, and this is "`+told+`"`)
	}
}

// As in a container that holds nothing but the program. Only another process can have another environment.
func TestASystemWithoutCertificatesCallsNobodyOverTLS(t *testing.T) {
	t.Parallel()
	if runtime.GOOS != "linux" {
		t.Skip("another system has functions for it")
	}
	const nowhere = "/no/such"
	if os.Getenv("SSL_CERT_FILE") != nowhere {
		again := exec.CommandContext(t.Context(), os.Args[0], "-test.v", "-test.run=^"+t.Name()+"$")
		again.Env = append(os.Environ(), "SSL_CERT_FILE="+nowhere, "SSL_CERT_DIR="+nowhere)
		if said, err := again.CombinedOutput(); err != nil || !strings.Contains(string(said), "--- PASS: "+t.Name()) {
			t.Errorf("%v: %s", err, said)
		}
		return
	}
	program := library(t)
	_, err := program.At("https://books.test")
	refused(t, err, "no neighbour can be called at https://…, because this system does not say which certificates are good: it has no list of them (on Linux the package ca-certificates does it)")
	if _, err := program.At("http://books.test"); err != nil {
		t.Errorf("the control: %v", err)
	}
}
