package main

import (
	"bytes"
	"encoding/json"
	"io/fs"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"google.golang.org/protobuf/encoding/prototext"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/pluginpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

const (
	place = "example.com/library/desk/v1"

	desk = `
		name: "library/desk/v1/desk.proto" package: "library.desk.v1" syntax: "proto3"
		options { go_package: "` + place + `;deskv1" }
		message_type { name: "AskRequest" }
		message_type { name: "AskResponse" }
		service {
			name: "DeskService"
			method { name: "Ask" input_type: ".library.desk.v1.AskRequest" output_type: ".library.desk.v1.AskResponse" options {} }
			method { name: "Tell" input_type: ".library.desk.v1.AskRequest" output_type: ".library.desk.v1.AskResponse" options {} }
		}`
	// Another file of the same contract.
	words = `
		name: "library/desk/v1/a_word.proto" package: "library.desk.v1" syntax: "proto3"
		options { go_package: "` + place + `;deskv1" }
		message_type { name: "Word" }`
)

// It lies beside the code of protoc-gen-go, whichever way that is told where to write.
func TestWhereItIsWritten(t *testing.T) {
	t.Parallel()
	for parameter, expected := range map[string]string{
		"":                      "example.com/library/desk/v1/library.desk.v1.contract.go",
		"paths=import":          "example.com/library/desk/v1/library.desk.v1.contract.go",
		"module=example.com":    "library/desk/v1/library.desk.v1.contract.go",
		"paths=source_relative": "library/desk/v1/library.desk.v1.contract.go",
		"paths=source_relative,Mlibrary/desk/v1/desk.proto=" + place: "library/desk/v1/library.desk.v1.contract.go",
	} {
		if files := slices.Collect(maps.Keys(written(t, parameter, desk))); !slices.Equal(files, []string{expected}) {
			t.Errorf("%q: %v", parameter, files)
		}
	}
	// Go would take it on Windows alone. It reads a system out of the name before the first dot.
	files := written(t, "paths=source_relative", strings.ReplaceAll(desk, "library.desk.v1", "desk_windows.v1"))
	if _, is := files["library/desk/v1/desk_windows_v1.contract.go"]; !is {
		t.Errorf("a package that is called as a system: %v", slices.Collect(maps.Keys(files)))
	}
}

// All files of the contract are in it, and only a method that names errors has a type of them.
func TestWhatIsWritten(t *testing.T) {
	t.Parallel()
	code := written(t, "paths=source_relative", desk, words)["library/desk/v1/library.desk.v1.contract.go"]
	for _, expected := range []string{
		"\npackage deskv1\n",
		"{File_library_desk_v1_a_word_proto, File_library_desk_v1_desk_proto}",
		"type DeskServiceAskProblem string",
		`DeskServiceAskProblem_NO_ANSWER DeskServiceAskProblem = "NO_ANSWER"`,
	} {
		if strings.Count(code, expected) != 1 {
			t.Errorf("%s stands not once in\n%s", expected, code)
		}
	}
	if strings.Contains(code, "Tell") {
		t.Errorf("a method without errors has a type of them:\n%s", code)
	}
}

// Other contracts use its messages, and there is nothing in it that a program carries out.
func TestAContractOfMessagesOnly(t *testing.T) {
	t.Parallel()
	if files := written(t, "", words); len(files) != 0 {
		t.Errorf("there is nothing to write, and here is %v", files)
	}
}

func TestWhatIsRefused(t *testing.T) {
	t.Parallel()
	streams := func(how string) string {
		return strings.Replace(desk, `name: "Tell"`, `name: "Tell" `+how, 1)
	}
	for _, one := range []struct {
		parameter string
		files     []string
		why       string
	}{
		{"", []string{streams("client_streaming: true")}, "library.desk.v1.DeskService.Tell streams, and the framework cannot do it yet"},
		{"", []string{streams("server_streaming: true")}, "library.desk.v1.DeskService.Tell streams, and the framework cannot do it yet"},
		{"tolls=b", []string{desk}, `there is no option "tolls", only those of protoc-gen-go`},
		{"tolls=b", []string{words}, `there is no option "tolls", only those of protoc-gen-go`},
		{"", []string{desk, strings.Replace(words, place, place+"/words", 1)}, "the code of library.desk.v1 is one package in Go, and here are two: " +
			`"example.com/library/desk/v1/words" and "example.com/library/desk/v1"`},
		{"", []string{strings.Replace(desk, place+";deskv1", "", 1)}, "library/desk/v1/desk.proto"},
	} {
		if said := ask(t, one.parameter, one.files...).GetError(); !strings.Contains(said, one.why) {
			t.Errorf("%s: %q", one.why, said)
		}
	}
}

// Two contracts use the messages of a third, and the names in them are such as nobody would choose. The
// code of all of them is built, and a program takes both: testdata/taken_test.go.
func TestTheCodeOfItIsBuilt(t *testing.T) {
	t.Parallel()
	const root, here = "../..", "protoc/protoc-gen-unisono-go/testdata"
	programs, out := t.TempDir(), t.TempDir()
	run(t, root, "go", "build", "-o", programs, "./protoc/protoc-gen-unisono", "./protoc/protoc-gen-unisono-go",
		"google.golang.org/protobuf/cmd/protoc-gen-go", "connectrpc.com/connect/v2/cmd/protoc-gen-connect-go")
	type object = map[string]any
	inline := func(value object) string {
		text, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		return string(text)
	}
	const code = "github.com/amsokol/unisono/" + here + "/generated"
	plugin := func(name string, opt ...string) object {
		return object{"local": filepath.Join(programs, name), "out": ".", "opt": opt}
	}
	config := inline(object{
		"version": "v2",
		"modules": []object{{"path": here + "/protos"}, {"path": "proto"}, {"path": ".cache/proto"}},
	})
	for _, name := range []string{"common", "desk", "shelves"} {
		plugins := []object{
			plugin("protoc-gen-go", "paths=source_relative"),
			plugin("protoc-gen-connect-go", "paths=source_relative", "package_suffix"),
			plugin("protoc-gen-unisono-go", "paths=source_relative"),
			plugin("protoc-gen-unisono", "mcp="+name+".mcp.json"),
		}
		template := inline(object{
			"version": "v2",
			// As ARCHITECTURE.md says for a contract that has options by a plain import.
			"managed": object{
				"enabled": true,
				"disable": []object{{"file_option": "go_package", "path": "buf/validate"}},
				"override": []object{
					{"file_option": "go_package_prefix", "value": code},
					{"file_option": "go_package_prefix", "path": "unisono", "value": "github.com/amsokol/unisono/library/go/generated"},
				},
			},
			"plugins": plugins,
		})
		run(t, root, "buf", "generate", "--config", config, "--template", template, "--output", out,
			"--path", here+"/protos/library/"+name)
	}
	// The code lies nowhere in the repository, and Go is told that it does.
	overlay := map[string]string{}
	err := filepath.WalkDir(out, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		inside, err := filepath.Rel(out, path)
		overlay[filepath.Join("testdata", "generated", inside)] = path
		return err
	})
	if err != nil {
		t.Fatal(err)
	}
	where := filepath.Join(t.TempDir(), "overlay.json")
	if err := os.WriteFile(where, []byte(inline(object{"Replace": overlay})), 0o600); err != nil {
		t.Fatal(err)
	}
	// The programs that vet runs do not know of the overlay.
	run(t, ".", "go", "test", "-vet=off", "-overlay", where, "./testdata")
}

func run(t *testing.T, in, program string, arguments ...string) {
	t.Helper()
	command := exec.CommandContext(t.Context(), program, arguments...)
	command.Dir = in
	if said, err := command.CombinedOutput(); err != nil {
		t.Fatalf("%s: %v\n%s", program, err, said)
	}
}

// written gives the files that the plugin makes of a contract.
func written(t *testing.T, parameter string, files ...string) map[string]string {
	t.Helper()
	answer := ask(t, parameter, files...)
	if answer.GetError() != "" {
		t.Fatal(answer.GetError())
	}
	all := map[string]string{}
	for _, file := range answer.GetFile() {
		all[file.GetName()] = file.GetContent()
	}
	return all
}

// ask asks the plugin as buf does. The first method names an error.
func ask(t *testing.T, parameter string, files ...string) *pluginpb.CodeGeneratorResponse {
	t.Helper()
	request := &pluginpb.CodeGeneratorRequest{Parameter: proto.String(parameter)}
	for _, one := range files {
		file := &descriptorpb.FileDescriptorProto{}
		if err := prototext.Unmarshal([]byte(one), file); err != nil {
			t.Fatal(err)
		}
		for _, service := range file.GetService() {
			// There is no code in Go for our options.
			named := protowire.AppendString(protowire.AppendTag(nil, options.Problems, protowire.BytesType), "NO_ANSWER")
			service.GetMethod()[0].GetOptions().ProtoReflect().SetUnknown(named)
		}
		request.ProtoFile = append(request.GetProtoFile(), file)
		request.FileToGenerate = append(request.GetFileToGenerate(), file.GetName())
	}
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
