package authz

import (
	"testing"

	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
)

// Of a oneof the logic has only the field that was set, so the extension would ask about one thing and the logic work on
// another. An `optional` field of proto3 has a oneof of its own, in which nothing can take its place.
func TestAFieldThatAnotherCanTakeThePlaceOfIsNoNumber(t *testing.T) {
	t.Parallel()
	field := func(name string, number, choice int32) *descriptorpb.FieldDescriptorProto {
		return &descriptorpb.FieldDescriptorProto{
			Name: &name, Number: &number, OneofIndex: &choice, Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum(),
			Label: descriptorpb.FieldDescriptorProto_LABEL_OPTIONAL.Enum(), Proto3Optional: new(choice == 1),
		}
	}
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: new("shelves.proto"), Package: new("library.shelves.v1"), Syntax: new("proto3"),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name:      new("LendRequest"),
			Field:     []*descriptorpb.FieldDescriptorProto{field("book_id", 1, 0), field("shelf_id", 2, 0), field("reader_id", 3, 1)},
			OneofDecl: []*descriptorpb.OneofDescriptorProto{{Name: new("what")}, {Name: new("_reader_id")}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	fields := file.Messages().Get(0).Fields()
	for name, expected := range map[string]bool{"book_id": false, "shelf_id": false, "reader_id": true} {
		if is := isNumber(fields.ByName(protoreflect.Name(name))); is != expected {
			t.Errorf("%s: %t", name, is)
		}
	}
}
