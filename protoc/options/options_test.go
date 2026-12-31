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

// A compiler may write a message in one piece or in several, and a list of numbers in one field or in
// one for each.
func TestEventIsReadHoweverItIsWritten(t *testing.T) {
	name, both := part(1, []byte("order.decided")), part(2, []byte{Poll, 7})
	each := []byte{2 << 3, Poll, 2 << 3, 7}
	for _, written := range [][]byte{
		part(Event, slices.Concat(name, both)),
		part(Event, slices.Concat(each, name)),
		slices.Concat(part(Event, name), part(Tool, []byte("other")), part(Event, both)),
	} {
		event := EventOf(method(t, written))
		if event == nil || event.Name != "order.decided" || !slices.Equal(event.Delivery, []uint64{Poll, 7}) {
			t.Errorf("%x is read as %+v", written, event)
		}
	}
	if event := EventOf(method(t, part(Event, nil))); event == nil || event.Name != "" || event.Delivery != nil {
		t.Errorf("an event without anything is read as %+v", event)
	}
	if event := EventOf(method(t, part(GoesOnIn, name))); event != nil {
		t.Errorf("another option is read as %+v", event)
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
