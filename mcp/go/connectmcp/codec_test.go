package connectmcp_test

import (
	"io"
	"net/http"
	"net/http/httptest"
	"runtime"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/genproto/googleapis/rpc/status"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoregistry"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/dynamicpb"
	_ "google.golang.org/protobuf/types/known/structpb"
	_ "google.golang.org/protobuf/types/known/typepb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	_ "github.com/amsokol/unisono/library/go/generated/unisono/signin/v1"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// room is a message with a map of enums, and with a place for JSON of any form.
func room(t *testing.T) proto.Message {
	t.Helper()
	field := func(name string, number int32, kind descriptorpb.FieldDescriptorProto_Type, of string) *descriptorpb.FieldDescriptorProto {
		label := descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL
		if strings.HasSuffix(of, "Entry") {
			label = descriptorpb.FieldDescriptorProto_LABEL_REPEATED
		}
		field := &descriptorpb.FieldDescriptorProto{Name: &name, Number: &number, Type: &kind, Label: &label}
		if of != "" {
			field.TypeName = &of
		}
		return field
	}
	const text, enum, message = descriptorpb.FieldDescriptorProto_TYPE_STRING, descriptorpb.FieldDescriptorProto_TYPE_ENUM,
		descriptorpb.FieldDescriptorProto_TYPE_MESSAGE
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("room.proto"), Syntax: proto.String("proto3"),
		Dependency: []string{"google/protobuf/struct.proto", "library/books/v1/books.proto"},
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Room"),
			Field: []*descriptorpb.FieldDescriptorProto{
				field("genre_of", 1, message, ".Room.GenreOfEntry"), field("notes", 2, message, ".google.protobuf.Struct"),
				field("nothing", 3, enum, ".google.protobuf.NullValue"),
			},
			NestedType: []*descriptorpb.DescriptorProto{{
				Name:    proto.String("GenreOfEntry"),
				Field:   []*descriptorpb.FieldDescriptorProto{field("key", 1, text, ""), field("value", 2, enum, ".library.books.v1.Genre")},
				Options: &descriptorpb.MessageOptions{MapEntry: proto.Bool(true)},
			}},
		}},
	}, protoregistry.GlobalFiles)
	if err != nil {
		t.Fatal(err)
	}
	return dynamicpb.NewMessage(file.Messages().Get(0))
}

// The codec of Connect takes such a field for one that is not there.
func TestANameThatAnEnumDoesNotHaveIsRefused(t *testing.T) {
	t.Parallel()
	const ofABook = `"@type":"type.googleapis.com/library.books.v1.Book"`
	for _, one := range []struct {
		into proto.Message
		text string
		// The field that is wrong, or "" when all is well.
		field, name string
	}{
		{&booksv1.Book{}, `{"genre":"GENRE_NOVEL","id":"dracula"}`, "", ""},
		{&booksv1.Book{}, `{"genre":"GENRE_NOVEL","shelf":"7","id":"dracula"}`, "", ""},
		{&booksv1.Book{}, `{"genre":99,"shelf":"7"}`, "", ""},
		{&booksv1.Book{}, `{"genre":null,"shelf":"7"}`, "", ""},
		{&booksv1.Book{}, `{"shelf":{"genre":"GENRE_OTHER"}}`, "", ""},
		{&booksv1.Book{}, `{"genre":"GENRE_OTHER"}`, "genre", "GENRE_OTHER"},
		{&booksv1.Book{}, `{"shelf":"7","genre":"GENRE_OTHER"}`, "genre", "GENRE_OTHER"},
		{&booksv1.Book{}, `{"genre":"1"}`, "genre", "1"},
		{&booksv1.FindBooksResponse{}, `{"books":[{"genre":"GENRE_NOVEL"},{"genre":"GENRE_OTHER"}]}`, "genre", "GENRE_OTHER"},
		{&descriptorpb.FieldOptions{}, `{"targets":["TARGET_TYPE_FILE","TARGET_TYPE_ROOM"]}`, "targets", "TARGET_TYPE_ROOM"},
		{&descriptorpb.FieldOptions{}, `{"edition_defaults":[{"edition":"EDITION_LAST"}]}`, "edition", "EDITION_LAST"},
		{&descriptorpb.FieldOptions{}, `{"editionDefaults":[{"edition":"EDITION_LAST"}]}`, "edition", "EDITION_LAST"},
		{room(t), `{"genreOf":{"a":"GENRE_NOVEL","shelf":"GENRE_POETRY"},"shelf":"7"}`, "", ""},
		{room(t), `{"genreOf":{"a":"GENRE_NOVEL","b":"GENRE_OTHER"}}`, "genre_of", "GENRE_OTHER"},
		{room(t), `{"notes":{"fields":{"a":{"nullValue":"NONE"}}},"nothing":"NULL_VALUE","shelf":"7"}`, "", ""},
		{&status.Status{}, `{"details":[{` + ofABook + `,"genre":"GENRE_NOVEL","shelf":"7"}, {}]}`, "", ""},
		{&status.Status{}, `{"details":[{"@type":"type.googleapis.com/google.protobuf.Struct","value":{"fields":7}}],"shelf":7}`, "", ""},
		{&status.Status{}, `{"details":[{` + ofABook + `,"genre":"GENRE_OTHER"}]}`, "genre", "GENRE_OTHER"},
		{&status.Status{}, `{"details":[{"genre":"GENRE_OTHER","shelf":{},` + ofABook + `}]}`, "genre", "GENRE_OTHER"},
		{&status.Status{}, `{"details":[{"@type":"type.googleapis.com/google.protobuf.Any","value":{` + ofABook + `,"genre":"GENRE_OTHER"}}]}`, "genre", "GENRE_OTHER"},
		{&status.Status{}, `{"details":[{"@type":"type.googleapis.com/google.protobuf.Any","value":{` + ofABook + `,"genre":"GENRE_NOVEL","shelf":7}}]}`, "", ""},
		{&status.Status{}, `{"details":[{"@type":"type.googleapis.com/google.protobuf.Value","value":{"nullValue":"NONE"},"nullValue":"NONE"}]}`, "", ""},
		{room(t), `{"notes":null,"nothing":"NULL_VALUE","shelf":"7"}`, "", ""},
		{room(t), `{"notes":null,"genreOf":{"a":"GENRE_OTHER"}}`, "genre_of", "GENRE_OTHER"},
		// This one has a field with the name `value`, and in it an Any.
		{&status.Status{}, `{"details":[{"@type":"type.googleapis.com/google.protobuf.Option","value":{` + ofABook + `,"genre":"GENRE_OTHER"}}]}`, "genre", "GENRE_OTHER"},
		// The options of a contract are extensions.
		{&descriptorpb.MethodOptions{}, `{"[unisono.signin.v1.callers]":"CALLERS_OTHER"}`, "callers", "CALLERS_OTHER"},
		{&descriptorpb.MethodOptions{}, `{"[unisono.signin.v1.callers]":"CALLERS_ANYONE","[unisono.signin.v1.other]":"CALLERS_OTHER"}`, "", ""},
		// Whatever stands in a field that is not known, it is passed over, as Connect does.
		{&booksv1.Book{}, `{"shelf":1e400,"id":"dracula"}`, "", ""},
		{&booksv1.Book{}, `{"shelf":[{"a":1,"a":2},[],"\ud83d\ude00"],"shelf":null,"id":"dracula"}`, "", ""},
	} {
		err := connectmcp.JSONCodec().UnmarshalRead(t.Context(), strings.NewReader(one.text), one.into)
		if one.field == "" {
			if err != nil {
				t.Errorf("%s: %v", one.text, err)
			}
			continue
		}
		expected := `the enum of the field ` + one.field + ` has no "` + one.name + `"`
		if err == nil || err.Error() != expected {
			t.Errorf("%s: %v", one.text, err)
		}
	}
	nothing := connectproto.NewJSONCodec().UnmarshalRead(t.Context(), strings.NewReader(""), &booksv1.Book{})
	if err := connectmcp.JSONCodec().UnmarshalRead(t.Context(), strings.NewReader(""), &booksv1.Book{}); err == nil || err.Error() != nothing.Error() {
		t.Errorf("%v, and Connect says: %v", err, nothing)
	}
	// What is wrong in another way is told as Connect has it, but no longer than that.
	for _, wrong := range []string{"", `{"id":7}`, `{"id":"dracula"`, `{"genre":` + strings.Repeat("7", 5000) + "}", `{"genre":"` + strings.Repeat("7", 5000) + `"}`} {
		err := connectmcp.JSONCodec().UnmarshalRead(t.Context(), strings.NewReader(wrong), &booksv1.Book{})
		if err == nil || len(err.Error()) > 600 {
			t.Errorf("%.40s: %v", wrong, err)
		}
	}
}

// A field that is not known comes from anybody, and holds what they like. As values of Go it would take fifty times
// the text and more.
//
//nolint:paralleltest // It counts the memory of all.
func TestAFieldThatIsNotKnownTakesNoMemory(t *testing.T) {
	for what, text := range map[string]string{
		"objects": `{"id":"dracula","shelf":[` + strings.Repeat("{},", 100_000) + `{}]}`,
		"names":   `{"id":"dracula","shelf":[` + strings.Repeat(`{"a":"b"},`, 30_000) + `{}]}`,
	} {
		var before, after runtime.MemStats
		runtime.ReadMemStats(&before)
		if err := connectmcp.JSONCodec().UnmarshalRead(t.Context(), strings.NewReader(text), &booksv1.Book{}); err != nil {
			t.Error(err)
		}
		runtime.ReadMemStats(&after)
		if took := after.TotalAlloc - before.TotalAlloc; took > 10*uint64(len(text)) {
			t.Errorf("%s: a text of %d KB takes %d KB", what, len(text)>>10, took>>10)
		}
	}
}

// The program that is asked may be newer. Its answer is of use without what is new.
func TestAnAnswerMayNameWhatIsNotKnown(t *testing.T) {
	t.Parallel()
	server := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		writer.Header().Set("Content-Type", "application/json")
		_, _ = io.WriteString(writer, `{"jsonrpc":"2.0","id":1,"result":{"structuredContent":{"book":{"title":"Dracula","genre":"GENRE_NEW","shelf":7}}}}`)
	}))
	defer server.Close()
	client := connect.NewClient(connectmcp.NewTransport(http.DefaultClient, server.URL))
	answer, err := booksv1.NewBooksServiceClient(client).GetBook(t.Context(), &booksv1.GetBookRequest{})
	if err != nil || answer.GetBook().GetTitle() != "Dracula" || answer.GetBook().HasGenre() {
		t.Errorf("%v, %v", answer, err)
	}
}

// A newer program names what this one does not know. Whoever looks only for what is new passes it over.
func TestAProgramIsToldWhatItNamesWrongly(t *testing.T) {
	t.Parallel()
	address := library(t).URL + "/mcp"
	for input, expected := range map[string]string{
		`{"name":"-","arguments":{"genre":"GENRE_OTHER"},"_meta":{"io.github.amsokol.unisono/method":"/library.books.v1.BooksService/FindBooks"}}`: `has no \"GENRE_OTHER\"`,
		`{"name":"-","arguments":{"shelf":"7"},"_meta":{"io.github.amsokol.unisono/method":"/library.books.v1.BooksService/FindBooks"}}`:           `"structuredContent":{}`,
		`{"name":"BorrowBook","arguments":{}}`: `{"code":-32602,"message":"There is no such tool."}`,
	} {
		text := `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":` + input + `}`
		request, err := http.NewRequestWithContext(t.Context(), http.MethodPost, address, strings.NewReader(text))
		if err != nil {
			t.Fatal(err)
		}
		request.Header.Set("Content-Type", "application/json")
		request.Header.Set("Accept", "application/json, text/event-stream")
		answer, err := http.DefaultClient.Do(request)
		if err != nil {
			t.Fatal(err)
		}
		said, err := io.ReadAll(answer.Body)
		if err != nil {
			t.Fatal(err)
		}
		_ = answer.Body.Close()
		if !strings.Contains(string(said), expected) {
			t.Errorf("%s: %s", input, said)
		}
	}
}
