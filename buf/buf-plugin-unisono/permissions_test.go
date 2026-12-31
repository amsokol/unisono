package main

import (
	"testing"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/types/descriptorpb"

	authzv1 "github.com/amsokol/unisono/library/go/generated/unisono/authz/v1"
)

// To proto an `optional` field of proto3 stands in a oneof of its own, and nothing can take its place there.
func TestAPermissionIsOnAFieldThatProto3CallsOptional(t *testing.T) {
	t.Parallel()
	rules := &descriptorpb.FieldOptions{}
	proto.SetExtension(rules, validate.E_Field, validate.FieldRules_builder{Required: new(true)}.Build())
	known := &descriptorpb.MethodOptions{}
	proto.SetExtension(known, authzv1.E_ToCall, authzv1.ToCall_builder{
		Needs: new("books.lend"), On: authzv1.Thing_builder{Type: new("book"), Id: new("book_id")}.Build(),
	}.Build())
	written, err := proto.Marshal(known)
	if err != nil {
		t.Fatal(err)
	}
	// The plugin knows no code of the options.
	needs := &descriptorpb.MethodOptions{}
	needs.ProtoReflect().SetUnknown(written)
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: new("books.proto"), Package: new("library.books.v1"), Syntax: new("proto3"),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: new("LendBookRequest"),
			Field: []*descriptorpb.FieldDescriptorProto{{
				Name: new("book_id"), Number: new(int32(1)), Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum(),
				Label:      descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL.Enum(),
				OneofIndex: new(int32(0)), Proto3Optional: new(true), Options: rules,
			}},
			OneofDecl: []*descriptorpb.OneofDescriptorProto{{Name: new("_book_id")}},
		}},
		Service: []*descriptorpb.ServiceDescriptorProto{{
			Name: new("BooksService"),
			Method: []*descriptorpb.MethodDescriptorProto{{
				Name: new("LendBook"), InputType: new(".library.books.v1.LendBookRequest"),
				OutputType: new(".library.books.v1.LendBookRequest"), Options: needs,
			}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if why, err := wrongPermission(file.Services().Get(0).Methods().Get(0)); why != "" || err != nil {
		t.Errorf("it says %q, %v", why, err)
	}
}
