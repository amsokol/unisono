package description

import (
	"bytes"
	"errors"
	"slices"
	"strings"
	"testing"

	"go.yaml.in/yaml/v3"
	"google.golang.org/protobuf/encoding/prototext"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/structpb"
	"google.golang.org/protobuf/types/pluginpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

// A shelf in every form that an enum has in an answer. What is asked holds the same book, and a message
// that no answer has.
const shelves = `
name: "shelves.proto" package: "shelves.v1" syntax: "editions" edition: EDITION_2024
dependency: "google/protobuf/struct.proto" option_dependency: "buf/validate/validate.proto"
service {
  name: "ShelvesService"
  method { name: "Put" input_type: ".shelves.v1.PutRequest" output_type: ".shelves.v1.PutResponse" options {} }
}
message_type {
  name: "PutRequest"
  field { name: "book" number: 1 type: TYPE_MESSAGE type_name: ".shelves.v1.Book" }
  field { name: "place" number: 2 type: TYPE_MESSAGE type_name: ".shelves.v1.Place" }
}
message_type { name: "Place" field { name: "kind" number: 1 type: TYPE_ENUM type_name: ".shelves.v1.Kind" } }
message_type {
  name: "PutResponse"
  field { name: "book" number: 1 type: TYPE_MESSAGE type_name: ".shelves.v1.Book" }
  field { name: "nothing" number: 2 type: TYPE_ENUM type_name: ".google.protobuf.NullValue" }
  field { name: "rules" number: 3 type: TYPE_MESSAGE type_name: ".shelves.v1.Rules" }
}
message_type {
  name: "Book"
  field { name: "kind" number: 1 type: TYPE_ENUM type_name: ".shelves.v1.Kind" }
  field { name: "kinds" number: 2 label: LABEL_REPEATED type: TYPE_ENUM type_name: ".shelves.v1.Kind" }
  field { name: "by_name" number: 3 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".shelves.v1.Book.ByNameEntry" }
  field { name: "cover" number: 4 type: TYPE_MESSAGE type_name: ".shelves.v1.Book.Cover" }
  field { name: "next" number: 5 type: TYPE_MESSAGE type_name: ".shelves.v1.Book" }
  nested_type {
    name: "ByNameEntry" options { map_entry: true }
    field { name: "key" number: 1 type: TYPE_STRING }
    field { name: "value" number: 2 type: TYPE_ENUM type_name: ".shelves.v1.Kind" }
  }
  nested_type { name: "Cover" field { name: "kind" number: 1 type: TYPE_ENUM type_name: ".shelves.v1.Kind" } }
}
message_type {
  name: "Rules"
  options { [openapi.v3.schema] { title: "What the contract says" } }
  field {
    name: "is_one" number: 1 type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options { [buf.validate.field] { enum { in: 1 } } }
  }
  field {
    name: "is_novel" number: 2 type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options { [buf.validate.field] { enum { const: 1 } } }
  }
  field {
    name: "each_is_one" number: 3 label: LABEL_REPEATED type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options { [buf.validate.field] { repeated { items { enum { in: 1 } } } } }
  }
  field {
    name: "each_by_name" number: 4 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".shelves.v1.Rules.EachByNameEntry"
    options { [buf.validate.field] { map { values { enum { in: 1 } } } } }
  }
  field {
    name: "not_heeded" number: 5 type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options { [buf.validate.field] { ignore: IGNORE_ALWAYS enum { in: 1 } } }
  }
  field {
    name: "no_poetry" number: 6 type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options { [buf.validate.field] { enum { not_in: [0, 2] } } }
  }
  field {
    name: "in_words" number: 7 type: TYPE_ENUM type_name: ".shelves.v1.Kind"
    options {
      [buf.validate.field] { cel { id: "sundays" message: "no poetry on Sundays" expression: "true" } }
      [openapi.v3.property] { title: "In words" }
    }
  }
  nested_type {
    name: "EachByNameEntry" options { map_entry: true }
    field { name: "key" number: 1 type: TYPE_STRING }
    field { name: "value" number: 2 type: TYPE_ENUM type_name: ".shelves.v1.Kind" }
  }
}
enum_type {
  name: "Kind"
  value { name: "KIND_UNSPECIFIED" number: 0 }
  value { name: "KIND_NOVEL" number: 1 }
  value { name: "KIND_POETRY" number: 2 }
}
source_code_info {
  location { path: [4, 3, 2, 0] span: [1, 1, 1] leading_comments: " What it is (-- or was --)\n" }
  location { path: [4, 3, 2, 1] span: [2, 1, 1] leading_comments: " Its kinds.\n" trailing_comments: " All of them.\n" }
}`

const known = "Known values: KIND_NOVEL, KIND_POETRY. A newer service may give others."

func TestAnAnswerMayHoldWhatIsNewer(t *testing.T) {
	t.Parallel()
	asked, given := described(t)
	for how, answer := range given {
		book, rules := answer.to("properties", "book"), answer.to("properties", "rules")
		for name, kind := range map[string]node{
			"a field":                book.to("properties", "kind"),
			"an item of a list":      book.to("properties", "kinds", "items"),
			"a value of a map":       book.to("properties", "byName", "additionalProperties"),
			"in a message":           book.to("properties", "cover", "properties", "kind"),
			"in the next book":       book.to("properties", "next", "properties", "kind"),
			"with a rule in words":   rules.to("properties", "inWords"),
			"with a rule for nobody": rules.to("properties", "notHeeded"),
		} {
			if kind.says["type"] != "string" || kind.says["enum"] != nil {
				t.Errorf("%s: %s: %v", how, name, kind.says)
			}
		}
		for name, message := range map[string]node{
			"the answer": answer, "the book": book, "the cover": book.to("properties", "cover"), "the rules": rules,
		} {
			if closed, said := message.says["additionalProperties"]; said {
				t.Errorf("%s: %s says of other fields: %v", how, name, closed)
			}
		}
		if nothing := answer.to("properties", "nothing"); nothing.says["type"] != "null" {
			t.Errorf("%s: a null is no string: %v", how, nothing.says)
		}
	}
	// Whoever makes code of the description finds the values that are known as an enum.
	if kinds := given["OpenAPI"].at("components", "schemas", "shelves.v1.Kind"); !strict(kinds) {
		t.Errorf("the values that are known: %v", kinds.says)
	}
	for how, question := range asked {
		place := question.to("properties", "place")
		for name, message := range map[string]node{"the question": question, "the place": place} {
			if message.says["additionalProperties"] != false {
				t.Errorf("%s: %s may hold other fields: %v", how, name, message.says)
			}
		}
		if !strict(place.to("properties", "kind")) {
			t.Errorf("%s: what may be asked with: %v", how, place.to("properties", "kind").says)
		}
	}
	// The book is in both. OpenAPI has one schema for it, and MCP one for each.
	if book := asked["MCP"].to("properties", "book"); book.says["additionalProperties"] != false ||
		!strict(book.to("properties", "kind")) {
		t.Errorf("a question with a book: %v", book.says)
	}
}

func TestAnAnswerKeepsWhatTheContractSays(t *testing.T) {
	t.Parallel()
	_, given := described(t)
	for how, answer := range given {
		book, rules := answer.to("properties", "book"), answer.to("properties", "rules")
		for field, expected := range map[string]any{
			"kind":   "What it is \n\n" + known,
			"kinds":  "Its kinds. All of them.\n\n" + known,
			"byName": known,
		} {
			if told := book.says["properties"].(object)[field].(object)["description"]; told != expected {
				t.Errorf("%s: %s: %q", how, field, told)
			}
		}
		for field, expected := range map[string]any{
			// These values the contract promises, so no other one comes.
			"isOne": nil, "isNovel": nil, "eachIsOne": nil, "eachByName": nil,
			"notHeeded": known,
			"noPoetry":  "Known values: KIND_NOVEL. A newer service may give others.",
			"inWords":   known + "\nno poetry on Sundays\n",
		} {
			if told := rules.says["properties"].(object)[field].(object)["description"]; told != expected {
				t.Errorf("%s: %s: %q", how, field, told)
			}
		}
		for name, kind := range map[string]node{
			"a list": rules.to("properties", "eachIsOne", "items"),
			"a map":  rules.to("properties", "eachByName", "additionalProperties"),
			"in":     rules.to("properties", "isOne"),
			"const":  rules.to("properties", "isNovel"),
		} {
			if !strict(kind) {
				t.Errorf("%s: what the contract promises, %s: %v", how, name, kind.says)
			}
		}
		if title := rules.says["title"]; title != "What the contract says" {
			t.Errorf("%s: the title of a message: %v", how, title)
		}
		if title := rules.to("properties", "inWords").says["title"]; title != "In words" {
			t.Errorf("%s: the title of a field: %v", how, title)
		}
	}
}

type object = map[string]any

// A schema, and the document in which it finds what it refers to.
type node struct {
	t          *testing.T
	root, says object
}

func strict(kind node) bool {
	values, _ := kind.says["enum"].([]any)
	return slices.Equal(values, []any{"KIND_UNSPECIFIED", "KIND_NOVEL", "KIND_POETRY"})
}

// at gives what stands at a place of the document.
func (n node) at(path ...string) node {
	return node{n.t, n.root, n.root}.to(path...)
}

// to goes on from here, and through each reference to what it means.
func (n node) to(path ...string) node {
	n.t.Helper()
	for _, name := range path {
		next, is := n.says[name].(object)
		if !is {
			n.t.Fatalf("there is no %s in %v", name, n.says)
		}
		n.says = next
		if reference, is := next["$ref"].(string); is {
			n = n.at(strings.Split(strings.TrimPrefix(reference, "#/"), "/")...)
		}
	}
	return n
}

// generated gives both descriptions of a contract, which imports one file of others: `openapi` and `mcp`.
func generated(t *testing.T, own *descriptorpb.FileDescriptorProto, other protoreflect.FileDescriptor) map[string]string {
	t.Helper()
	question, err := proto.Marshal(&pluginpb.CodeGeneratorRequest{
		FileToGenerate: []string{own.GetName()},
		ProtoFile:      []*descriptorpb.FileDescriptorProto{protodesc.ToFileDescriptorProto(other), own},
	})
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	both := func(c *contract.Contract) (map[string]string, error) {
		openapi, broken := OpenAPI(c)
		mcp, err := Tools(c)
		return map[string]string{"openapi": string(openapi), "mcp": string(mcp)}, errors.Join(broken, err)
	}
	if err := contract.Answer(bytes.NewReader(question), &out, both); err != nil {
		t.Fatal(err)
	}
	answer := &pluginpb.CodeGeneratorResponse{}
	if err := proto.Unmarshal(out.Bytes(), answer); err != nil || answer.Error != nil {
		t.Fatal(err, answer.GetError())
	}
	written := map[string]string{}
	for _, file := range answer.GetFile() {
		written[file.GetName()] = file.GetContent()
	}
	return written
}

// described gives how each description writes the question and the answer of the only method.
func described(t *testing.T) (asked, given map[string]node) {
	t.Helper()
	shelf := &descriptorpb.FileDescriptorProto{}
	if err := prototext.Unmarshal([]byte(shelves), shelf); err != nil {
		t.Fatal(err)
	}
	// There is no code in Go for our options.
	tool := protowire.AppendVarint(protowire.AppendTag(nil, options.Tool, protowire.VarintType), 1)
	shelf.GetService()[0].GetMethod()[0].GetOptions().ProtoReflect().SetUnknown(tool)
	documents := map[string]node{}
	for name, content := range generated(t, shelf, structpb.File_google_protobuf_struct_proto) {
		var document object
		if err := yaml.Unmarshal([]byte(content), &document); err != nil {
			t.Fatal(err)
		}
		documents[name] = node{t, document, document}
	}
	put := documents["mcp"].says["tools"].([]any)[0].(object)
	input, output := put["inputSchema"].(object), put["outputSchema"].(object)
	openapi := documents["openapi"]
	return map[string]node{
		"OpenAPI": openapi.at("components", "schemas", "shelves.v1.PutRequest"),
		"MCP":     {t, input, input},
	}, map[string]node{
		"OpenAPI": openapi.at("components", "schemas", "shelves.v1.PutResponse"),
		"MCP":     {t, output, output},
	}
}
