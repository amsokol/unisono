// Package contract is what our plugins of protoc have in common: how they are asked, and what a
// contract is. buf asks them in the same way.
package contract

import (
	"errors"
	"fmt"
	"io"
	"regexp"
	"slices"

	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/pluginpb"

	"github.com/amsokol/unisono/protoc/options"
)

// A Contract is what a plugin is given: the files of the contract itself and all that they import.
type Contract struct {
	// Parameter is what `opt` says in buf.gen.yaml, and `--unisono_opt` to protoc.
	Parameter string
	// Files are all files, each after those that it imports.
	Files []*descriptorpb.FileDescriptorProto
	// Request is all that was asked, for a library that reads it by itself.
	Request *pluginpb.CodeGeneratorRequest
	own     []string
}

// Answer reads what is asked and answers with the files that write makes.
func Answer(in io.Reader, out io.Writer, write func(*Contract) (map[string]string, error)) error {
	asked, err := io.ReadAll(in)
	if err != nil {
		return err
	}
	request := &pluginpb.CodeGeneratorRequest{}
	if err := proto.Unmarshal(asked, request); err != nil {
		return err
	}
	response := &pluginpb.CodeGeneratorResponse{
		SupportedFeatures: proto.Uint64(uint64(
			pluginpb.CodeGeneratorResponse_FEATURE_PROTO3_OPTIONAL |
				pluginpb.CodeGeneratorResponse_FEATURE_SUPPORTS_EDITIONS)),
		MinimumEdition: proto.Int32(int32(descriptorpb.Edition_EDITION_PROTO3)),
		MaximumEdition: proto.Int32(int32(descriptorpb.Edition_EDITION_2024)),
	}
	files, err := write(&Contract{
		Parameter: request.GetParameter(),
		Files:     request.GetProtoFile(),
		Request:   request,
		own:       request.GetFileToGenerate(),
	})
	if err != nil {
		// What is wrong with a contract goes into the answer: buf and protoc show it to the person.
		response.Error = proto.String(err.Error())
	}
	for name, content := range files {
		response.File = append(response.File, &pluginpb.CodeGeneratorResponse_File{
			Name:    proto.String(name),
			Content: proto.String(content),
		})
	}
	answer, err := proto.Marshal(response)
	if err != nil {
		return err
	}
	_, err = out.Write(answer)
	return err
}

// Package gives the package of the contract. There is one: a program takes a contract as a whole.
func (c *Contract) Package() (protoreflect.FullName, error) {
	var names []string
	for _, file := range c.Files {
		if slices.Contains(c.own, file.GetName()) && !slices.Contains(names, file.GetPackage()) {
			names = append(names, file.GetPackage())
		}
	}
	slices.Sort(names)
	if len(names) != 1 || names[0] == "" {
		return "", fmt.Errorf("a contract is one package with a name, and here are: %q", names)
	}
	return protoreflect.FullName(names[0]), nil
}

// Methods gives the methods of the contract, in the order of the files. What they take and give is
// a message of the contract itself and says what is in it, or the code and the descriptions would
// not hold all of it.
func (c *Contract) Methods() ([]protoreflect.MethodDescriptor, error) {
	files, err := c.ownFiles()
	if err != nil {
		return nil, err
	}
	var methods []protoreflect.MethodDescriptor
	for _, file := range files {
		if err := refuseAny(file.Messages()); err != nil {
			return nil, err
		}
		for i := range file.Services().Len() {
			service := file.Services().Get(i)
			for j := range service.Methods().Len() {
				method := service.Methods().Get(j)
				if err := errors.Join(
					stands(method, "takes", method.Input()), stands(method, "gives", method.Output()), named(method),
				); err != nil {
					return nil, err
				}
				methods = append(methods, method)
			}
		}
	}
	return methods, nil
}

// Unary refuses a method that streams. The descriptions tell of one, and no code of ours can carry it out.
func Unary(methods []protoreflect.MethodDescriptor) error {
	for _, method := range methods {
		if method.IsStreamingClient() || method.IsStreamingServer() {
			return fmt.Errorf("%s streams, and the framework cannot do it yet", method.FullName())
		}
	}
	return nil
}

// Enums gives the enums of the contract, also those that stand in a message.
func (c *Contract) Enums() ([]protoreflect.EnumDescriptor, error) {
	files, err := c.ownFiles()
	if err != nil {
		return nil, err
	}
	var enums []protoreflect.EnumDescriptor
	var in func(protoreflect.EnumDescriptors, protoreflect.MessageDescriptors)
	in = func(here protoreflect.EnumDescriptors, messages protoreflect.MessageDescriptors) {
		for i := range here.Len() {
			enums = append(enums, here.Get(i))
		}
		for i := range messages.Len() {
			in(messages.Get(i).Enums(), messages.Get(i).Messages())
		}
	}
	for _, file := range files {
		in(file.Enums(), file.Messages())
	}
	return enums, nil
}

// ownFiles gives the files of the contract itself, in the order of their names.
func (c *Contract) ownFiles() ([]protoreflect.FileDescriptor, error) {
	all, err := protodesc.NewFiles(&descriptorpb.FileDescriptorSet{File: c.Files})
	if err != nil {
		return nil, err
	}
	var own []protoreflect.FileDescriptor
	for _, path := range slices.Sorted(slices.Values(c.own)) {
		file, err := all.FindFileByPath(path)
		if err != nil {
			return nil, err
		}
		own = append(own, file)
	}
	return own, nil
}

// stands refuses a message that is not at the top of a file of the package of the method.
func stands(method protoreflect.MethodDescriptor, how string, message protoreflect.MessageDescriptor) error {
	if message.Parent() == message.ParentFile() && message.ParentFile().Package() == method.ParentFile().Package() {
		return nil
	}
	return fmt.Errorf("%s %s %s: what a method takes and gives stands at the top of a file of its own contract",
		method.FullName(), how, message.FullName())
}

// Problems gives the names of the errors that the method declares.
func Problems(method protoreflect.MethodDescriptor) []string {
	return options.Texts(method, options.Problems)
}

// As google.rpc.ErrorInfo wants the reason of an error to be written.
var isName = regexp.MustCompile(`^[A-Z][A-Z0-9_]{1,61}[A-Z0-9]$`)

// named refuses a name of an error that nobody could give or tell from another.
func named(method protoreflect.MethodDescriptor) error {
	names := Problems(method)
	for i, name := range names {
		if !isName.MatchString(name) {
			return fmt.Errorf("%s: the name of an error is written like BOOK_NOT_FOUND, in 3 to 63 characters, and not %q",
				method.FullName(), name)
		}
		if slices.Contains(names[:i], name) {
			return fmt.Errorf("%s: the error %s is declared twice", method.FullName(), name)
		}
	}
	return nil
}

// refuseAny refuses fields that may hold any message.
func refuseAny(messages protoreflect.MessageDescriptors) error {
	const anything = "google.protobuf.Any"
	for i := range messages.Len() {
		message := messages.Get(i)
		for j := range message.Fields().Len() {
			if field := message.Fields().Get(j); field.Message() != nil && field.Message().FullName() == anything {
				return fmt.Errorf("%s is %s: a contract says what it takes and gives", field.FullName(), anything)
			}
		}
		// The entry of a map is a message inside too.
		if err := refuseAny(message.Messages()); err != nil {
			return err
		}
	}
	return nil
}

// Path is the address of a method, as Connect has it.
func Path(method protoreflect.MethodDescriptor) string {
	return "/" + string(method.Parent().FullName()) + "/" + string(method.Name())
}
