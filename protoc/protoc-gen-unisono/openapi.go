package main

import (
	"encoding/json"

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

// openAPI describes the methods as addresses that take and give JSON.
func openAPI(c *contract.Contract) ([]byte, error) {
	methods, err := c.Methods()
	if err != nil {
		return nil, err
	}
	in, err := c.Package()
	if err != nil {
		return nil, err
	}
	var services []string
	operations := map[protoreflect.FullName]*openapiv3.Operation{}
	for _, method := range methods {
		services = append(services, string(method.Parent().FullName()))
		operations[method.FullName()] = operation(method)
	}
	files, err := protodesc.NewFiles(&descriptorpb.FileDescriptorSet{File: withOperations(c.Files, operations)})
	if err != nil {
		return nil, err
	}
	type object = map[string]any
	base, err := json.Marshal(object{
		"openapi": "3.1.0",
		"info": object{
			"title": string(in.Parent()),
			// A package ends in it, which buf lint looks after.
			"version": string(in.Name()),
			"description": "The errors that an operation names come with a detail of the type google.rpc.ErrorInfo: " +
				"its reason is the name.",
		},
		"components": object{"securitySchemes": object{
			bearer: object{"type": "http", "scheme": "bearer", "bearerFormat": "JWT"},
		}},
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

// withOperations gives the files with one thing more: each method has its operation in the option of
// OpenAPI, which the converter reads.
func withOperations(
	contract []*descriptorpb.FileDescriptorProto, operations map[protoreflect.FullName]*openapiv3.Operation,
) []*descriptorpb.FileDescriptorProto {
	var files []*descriptorpb.FileDescriptorProto
	for _, file := range contract {
		file = proto.CloneOf(file)
		for _, service := range file.GetService() {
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
		files = append(files, file)
	}
	return files
}
