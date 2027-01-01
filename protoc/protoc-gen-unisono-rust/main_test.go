package main

import (
	"bytes"
	"os/exec"
	"strings"
	"testing"

	"google.golang.org/protobuf/encoding/prototext"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/pluginpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/description"
)

// Cargo formats the root of the crate as the application has set it, and no other file that is
// generated. What it changes is not what was generated, so nothing may be left for it to change.
func TestTheRootOfTheCrateHasEveryForm(t *testing.T) {
	t.Parallel()
	for _, name := range []string{
		"library.desk.v1", "library.a_quite_long_name.of_a_part.that_nobody_would_choose.v1alpha1",
	} {
		root := crate(name, true)
		for _, form := range []string{
			"max_width=100", "max_width=60", "max_width=160,use_small_heuristics=Max", "hard_tabs=true", "tab_spaces=2",
		} {
			rustfmt := exec.CommandContext(t.Context(), "rustfmt", "--edition", "2024", "--config", form)
			rustfmt.Stdin = strings.NewReader(root)
			if formatted, err := rustfmt.Output(); err != nil || string(formatted) != root {
				t.Errorf("%s, %s: %v\n%s", name, form, err, formatted)
			}
		}
	}
}

// The plugins of others write the modules, so a name has to be the one that they give.
func TestANameThatRustKeepsForItself(t *testing.T) {
	t.Parallel()
	for name, expected := range map[string]string{
		"library.books.v1": "crate::proto::library::books::v1",
		"library.type.v1":  "crate::proto::library::r#type::v1",
		"library.gen.v1":   "crate::proto::library::r#gen::v1",
	} {
		if got := module("crate::proto", name); got != expected {
			t.Errorf("%s: %s", name, got)
		}
		if err := nameable(name); err != nil {
			t.Error(err)
		}
	}
	if nameable("library.self.v1") == nil {
		t.Error("no module of Rust is named self")
	}
}

const (
	limits  = "library.desk.v1.validate.rs"
	service = "library.desk.v1.mod.rs"
	taken   = "library.desk.v1.contract.rs"
)

// A crate is made, or only what no other plugin writes, for those who put the code together in
// another way.
func TestWhatIsWritten(t *testing.T) {
	t.Parallel()
	crate := written(t, "tools=../desk.mcp.json", true)
	if len(crate) != 2 {
		t.Fatalf("a crate is two files, and here are %d", len(crate))
	}
	for _, file := range []string{limits, service, taken} {
		if strings.Count(crate["lib.rs"], `include!("`+file+`")`) != 1 {
			t.Errorf("%s stands not once in\n%s", file, crate["lib.rs"])
		}
	}
	for _, said := range []string{"packaging", "packaging=true"} {
		if written(t, "tools=../desk.mcp.json,"+said, true)["lib.rs"] != crate["lib.rs"] {
			t.Errorf("%s does not give what is written when nothing is said", said)
		}
	}

	alone := written(t, "tools=../desk.mcp.json,packaging=false", true)
	if len(alone) != 1 || alone[taken] != crate[taken] {
		t.Errorf("without packaging the contract alone is written, and here is %v", alone)
	}
	elsewhere := written(t, "tools=../desk.mcp.json,packaging=false,proto_module=crate::gen::buffa", true)
	for _, line := range []string{
		"descriptors: crate::r#gen::buffa::library::desk::v1::FILE_DESCRIPTOR_SET_BYTES,",
		"type Input = crate::r#gen::buffa::library::desk::v1::AskRequest;",
		"type Answer = crate::r#gen::buffa::library::desk::v1::AskResponse;",
	} {
		if !strings.Contains(elsewhere[taken], line) {
			t.Errorf("%s stands not in\n%s", line, elsewhere[taken])
		}
	}
}

// Other contracts use its messages, and there is nothing in it that a program carries out.
func TestAContractOfMessagesOnly(t *testing.T) {
	t.Parallel()
	crate := written(t, "", false)
	if len(crate) != 1 || !strings.Contains(crate["lib.rs"], `include!("`+limits+`")`) {
		t.Errorf("the limits are not in %v", crate)
	}
	for _, file := range []string{service, taken} {
		if strings.Contains(crate["lib.rs"], file) {
			t.Errorf("%s is not there, and stands in\n%s", file, crate["lib.rs"])
		}
	}
	if alone := written(t, "packaging=false", false); len(alone) != 0 {
		t.Errorf("there is nothing to write, and here is %v", alone)
	}
}

func TestOptionsThatSayNothing(t *testing.T) {
	t.Parallel()
	for parameter, why := range map[string]string{
		"":                                      "say where the tools of MCP are",
		"tools=":                                "say where the tools of MCP are",
		"tools=a,packaging=no":                  `packaging is true or false, and not "no"`,
		"tools=a,tolls=b":                       `there is no option "tolls"`,
		"tools=a,proto_module=crate::gen":       "proto_module is for packaging=false",
		"tools=a,packaging=false,proto_module=": `"" is no path of modules in Rust`,
		"tools=a,packaging=false,proto_module=crate.proto": `"crate.proto" is no path of modules in Rust`,
	} {
		if said := ask(t, parameter, true).GetError(); !strings.Contains(said, why) {
			t.Errorf("%s: %q", parameter, said)
		}
	}
}

// written gives the files that the plugin makes of a contract.
func written(t *testing.T, parameter string, hasMethods bool) map[string]string {
	t.Helper()
	answer := ask(t, parameter, hasMethods)
	if answer.GetError() != "" {
		t.Fatal(answer.GetError())
	}
	files := map[string]string{}
	for _, file := range answer.GetFile() {
		files[file.GetName()] = file.GetContent()
	}
	return files
}

// ask asks the plugin as buf does.
func ask(t *testing.T, parameter string, hasMethods bool) *pluginpb.CodeGeneratorResponse {
	t.Helper()
	request := &pluginpb.CodeGeneratorRequest{}
	file := `
		name: "desk.proto" package: "library.desk.v1" syntax: "proto3"
		message_type { name: "AskRequest" }
		message_type { name: "AskResponse" }`
	if hasMethods {
		file += `
		service {
			name: "DeskService"
			method { name: "Ask" input_type: ".library.desk.v1.AskRequest" output_type: ".library.desk.v1.AskResponse" }
		}`
	}
	if err := prototext.Unmarshal([]byte(`file_to_generate: "desk.proto" proto_file {`+file+`}`), request); err != nil {
		t.Fatal(err)
	}
	request.Parameter = proto.String(parameter)
	asked, err := proto.Marshal(request)
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := contract.Answer(bytes.NewReader(asked), &out, write); err != nil {
		t.Fatal(err)
	}
	answer := &pluginpb.CodeGeneratorResponse{}
	if err := proto.Unmarshal(out.Bytes(), answer); err != nil {
		t.Fatal(err)
	}
	return answer
}

func TestTheModuleOfAService(t *testing.T) {
	t.Parallel()
	for service, module := range map[protoreflect.Name]string{
		"BooksService":     "books_service",
		"HTTPBooksService": "http_books_service",
		"Desk2Service":     "desk2_service",
		"Match":            "r#match",
	} {
		if got := moduleOf(service); got != module {
			t.Errorf("%s has the module %s, and not %s", service, got, module)
		}
	}
}

// A field that says whether it is there is an Option in Rust, and another one is none.
func TestAnEventWhoseFieldsSayWhetherTheyAreThereOrNot(t *testing.T) {
	t.Parallel()
	for presence, lines := range map[string][]string{
		"EXPLICIT": {
			`question.after.is_none() && question.limit.is_none()`,
			`question.after = after.map(::core::convert::Into::into);`,
			`question.limit = ::core::option::Option::Some(limit);`,
			`(news.events.len(), news.mark.as_deref().unwrap_or_default())`,
		},
		"IMPLICIT": {
			`question.after.is_empty() && question.limit == 0`,
			`question.after = after.unwrap_or_default().to_owned();`,
			`question.limit = limit;`,
			`(news.events.len(), news.mark.as_str())`,
		},
	} {
		file := &descriptorpb.FileDescriptorProto{}
		if err := prototext.Unmarshal([]byte(`
			name: "desk.proto" package: "library.desk.v1" syntax: "editions" edition: EDITION_2024
			options { features { field_presence: `+presence+` } }
			message_type {
				name: "Said"
				field { name: "after" number: 1 type: TYPE_STRING label: LABEL_OPTIONAL }
				field { name: "limit" number: 2 type: TYPE_INT32 label: LABEL_OPTIONAL }
				field { name: "events" number: 3 type: TYPE_STRING label: LABEL_REPEATED }
				field { name: "mark" number: 4 type: TYPE_STRING label: LABEL_OPTIONAL }
			}`), file); err != nil {
			t.Fatal(err)
		}
		made, err := protodesc.NewFile(file, nil)
		if err != nil {
			t.Fatal(err)
		}
		field := made.Messages().Get(0).Fields().ByName
		written := listened("ListQuestions", &description.Event{
			Name: "question.asked", Most: 50, After: field("after"), Limit: field("limit"), Events: field("events"), Mark: field("mark"),
		})
		for _, line := range append(lines, `impl ::unisono::Event for ListQuestions`, `NAME: &'static str = "question.asked";`, `MOST: u32 = 50;`) {
			if !strings.Contains(written, line) {
				t.Errorf("%s: %s stands not in\n%s", presence, line, written)
			}
		}
	}
}
