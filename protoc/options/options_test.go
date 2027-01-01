package options

import (
	"slices"
	"testing"

	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
)

// method gives one whose options are written like this.
func method(t *testing.T, written []byte) protoreflect.MethodDescriptor {
	t.Helper()
	said := &descriptorpb.MethodOptions{}
	said.ProtoReflect().SetUnknown(written)
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("orders.proto"),
		Service: []*descriptorpb.ServiceDescriptorProto{{
			Name: proto.String("Orders"),
			Method: []*descriptorpb.MethodDescriptorProto{{
				Name: proto.String("List"), InputType: proto.String(".Order"), OutputType: proto.String(".Order"),
				Options: said,
			}},
		}},
		MessageType: []*descriptorpb.DescriptorProto{{Name: proto.String("Order")}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	return file.Services().Get(0).Methods().Get(0)
}

func part(number protowire.Number, value []byte) []byte {
	return protowire.AppendBytes(protowire.AppendTag(nil, number, protowire.BytesType), value)
}

// A compiler may write a message in one piece or in several. What a contract that was written for 0.9 says behind the name,
// how the event is delivered, is nothing that anybody reads.
func TestEventIsReadHoweverItIsWritten(t *testing.T) {
	name, delivery := part(1, []byte("order.decided")), part(2, []byte{1})
	for _, written := range [][]byte{
		part(Event, name),
		part(Event, slices.Concat(name, delivery)),
		slices.Concat(part(Event, name), part(Tool, []byte("other")), part(Event, delivery)),
	} {
		if event, isTold := EventOf(method(t, written)); event != "order.decided" || !isTold {
			t.Errorf("%x is read as %q, %t", written, event, isTold)
		}
	}
	if event, isTold := EventOf(method(t, part(Event, nil))); event != "" || !isTold {
		t.Errorf("an event without anything is read as %q, %t", event, isTold)
	}
	if event, isTold := EventOf(method(t, part(GoesOnIn, name))); event != "" || isTold {
		t.Errorf("another option is read as %q, %t", event, isTold)
	}
}

func TestPermissionIsReadHoweverItIsWritten(t *testing.T) {
	needs, kind, id := part(1, []byte("books.lend")), part(1, []byte("book")), part(2, []byte("book_id"))
	for _, written := range [][]byte{
		part(ToCall, slices.Concat(needs, part(3, slices.Concat(kind, id)))),
		slices.Concat(part(ToCall, needs), part(ToSee, part(1, []byte("books.see"))), part(ToCall, part(3, id)), part(ToCall, part(3, kind))),
	} {
		said := PermissionOf(method(t, written), ToCall)
		if said == nil || said.Needs != "books.lend" || said.NeedsNothing || said.On == nil || *said.On != (Thing{"book", "book_id"}) {
			t.Errorf("%x is read as %+v", written, said)
		}
	}
	nothing := PermissionOf(method(t, part(ToSee, []byte{2 << 3, 1})), ToSee)
	if nothing == nil || nothing.Needs != "" || !nothing.NeedsNothing || nothing.On != nil {
		t.Errorf("one that needs nothing is read as %+v", nothing)
	}
	if said := PermissionOf(method(t, part(ToSee, needs)), ToCall); said != nil {
		t.Errorf("another option is read as %+v", said)
	}
}
