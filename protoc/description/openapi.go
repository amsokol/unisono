// Package description writes what a contract says for those who call it: over Connect, in OpenAPI, and
// over MCP, as a server of MCP lists its tools and events.
package description

import (
	"encoding/json"
	"slices"

	"connectrpc.com/protoc-gen-connect-openapi/converter"
	openapiv3 "github.com/google/gnostic/openapiv3"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

const bearer = "bearer"

// OpenAPI describes the methods as addresses that take and give JSON, but for those that stream their answers: a client
// that somebody makes of such a description reads one answer. It is written in YAML.
func OpenAPI(c *contract.Contract) ([]byte, error) {
	methods, err := c.Methods()
	if err != nil {
		return nil, err
	}
	methods = slices.DeleteFunc(methods, protoreflect.MethodDescriptor.IsStreamingServer)
	in, err := c.Package()
	if err != nil {
		return nil, err
	}
	var services []string
	type object = map[string]any
	names := object{}
	operations := map[protoreflect.FullName]*openapiv3.Operation{}
	for _, method := range methods {
		if problems := contract.Problems(method); len(problems) > 0 {
			// Nothing refers to it: an error can also be one that this description does not know yet.
			names[string(method.FullName())+"Error"] = object{
				"type":        "string",
				"enum":        problems,
				"description": "The errors that " + string(method.Name()) + " names. A newer service may know more of them.",
			}
		}
		services = append(services, string(method.Parent().FullName()))
		operations[method.FullName()] = operation(method)
	}
	answers, err := openAnswers(methods)
	if err != nil {
		return nil, err
	}
	files, err := protodesc.NewFiles(&descriptorpb.FileDescriptorSet{File: withNotes(c.Files, operations, answers)})
	if err != nil {
		return nil, err
	}
	base, err := json.Marshal(object{
		"openapi": "3.1.0",
		"info": object{
			"title": string(in.Parent()),
			// A package ends in it, which buf lint looks after.
			"version": string(in.Name()),
			"description": "The errors that an operation names come with a detail of the type google.rpc.ErrorInfo: " +
				"its reason is the name. " +
				"The names are in the schema `<service>.<method>Error`.",
		},
		"components": object{
			"schemas": names,
			"securitySchemes": object{
				bearer: object{"type": "http", "scheme": "bearer", "bearerFormat": "JWT"},
			},
		},
	})
	if err != nil {
		return nil, err
	}
	return converter.GenerateSingle(
		converter.WithFiles(files),
		converter.WithBaseOpenAPI(base),
		converter.WithContentTypes("json"),
		converter.WithServicePatterns(services),
		converter.WithTrimUnusedTypes(true),
		// The document is one package, and whoever makes code of it names types and methods after these:
		// CopiesService and takeCopy.
		converter.WithShortServiceTags(true),
		converter.WithShortOperationIds(true),
	)
}

// operation says in the way of OpenAPI what the converter cannot read in our options.
func operation(method protoreflect.MethodDescriptor) *openapiv3.Operation {
	says := &openapiv3.Operation{Description: describe(method)}
	if options.Number(method, options.Callers) == options.SignedIn {
		says.Security = []*openapiv3.SecurityRequirement{{
			AdditionalProperties: []*openapiv3.NamedStringArray{{Name: bearer, Value: &openapiv3.StringArray{}}},
		}}
	}
	return says
}

// withNotes gives the files with what the converter cannot know of methods, messages and fields. It
// reads it in the options of OpenAPI and in the comments.
func withNotes(
	contract []*descriptorpb.FileDescriptorProto,
	operations map[protoreflect.FullName]*openapiv3.Operation, answers answerNotes,
) []*descriptorpb.FileDescriptorProto {
	var files []*descriptorpb.FileDescriptorProto
	for _, file := range contract {
		file = proto.CloneOf(file)
		for _, service := range file.GetService() {
			// The converter would leave their messages there, and nothing that refers to them. That the comments are found by
			// the place of a method does no harm: each of the others has its note.
			service.Method = slices.DeleteFunc(service.GetMethod(), (*descriptorpb.MethodDescriptorProto).GetServerStreaming)
			for _, method := range service.GetMethod() {
				name := file.GetPackage() + "." + service.GetName() + "." + method.GetName()
				if says, known := operations[protoreflect.FullName(name)]; known {
					if method.Options == nil {
						method.Options = &descriptorpb.MethodOptions{}
					}
					proto.SetExtension(method.Options, openapiv3.E_Operation, says)
				}
			}
		}
		answers.on(file)
		files = append(files, file)
	}
	return files
}
