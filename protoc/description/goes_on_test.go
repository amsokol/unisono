package description

import (
	"reflect"
	"testing"

	"google.golang.org/protobuf/encoding/prototext"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/types/descriptorpb"

	"github.com/amsokol/unisono/protoc/options"
)

// The answer has more than one order in it: the one that is meant, an older one inside of it, and
// those in a list and in a map. The number has another name in the JSON of the question.
const orders = `
name: "orders.proto" package: "orders.v1" syntax: "editions" edition: EDITION_2024
option_dependency: "buf/validate/validate.proto"
service {
  name: "OrdersService"
  method { name: "OrderBook" input_type: ".orders.v1.OrderBookRequest" output_type: ".orders.v1.OrderBookResponse" options {} }
  method {
    name: "GetOrder" input_type: ".orders.v1.GetOrderRequest" output_type: ".orders.v1.GetOrderResponse"
    options { idempotency_level: NO_SIDE_EFFECTS }
  }
}
message_type { name: "OrderBookRequest" }
message_type { name: "GetOrderRequest" field { name: "order_id" number: 1 type: TYPE_STRING json_name: "order" } }
message_type {
  name: "OrderBookResponse"
  field {
    name: "order" number: 1 type: TYPE_MESSAGE type_name: ".orders.v1.Order"
    options { [buf.validate.field] { required: true } }
  }
  field { name: "others" number: 2 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".orders.v1.Order" }
  field { name: "by_reader" number: 3 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".orders.v1.OrderBookResponse.ByReaderEntry" }
  nested_type {
    name: "ByReaderEntry" options { map_entry: true }
    field { name: "key" number: 1 type: TYPE_STRING }
    field { name: "value" number: 2 type: TYPE_MESSAGE type_name: ".orders.v1.Order" }
  }
}
message_type {
  name: "GetOrderResponse"
  field {
    name: "order" number: 1 type: TYPE_MESSAGE type_name: ".orders.v1.Order"
    options { [buf.validate.field] { required: true } }
  }
  field { name: "others" number: 2 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".orders.v1.Order" }
  field { name: "by_reader" number: 3 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".orders.v1.GetOrderResponse.ByReaderEntry" }
  nested_type {
    name: "ByReaderEntry" options { map_entry: true }
    field { name: "key" number: 1 type: TYPE_STRING }
    field { name: "value" number: 2 type: TYPE_MESSAGE type_name: ".orders.v1.Order" }
  }
}
message_type {
  name: "Order"
  field { name: "order_id" number: 1 type: TYPE_STRING options { [buf.validate.field] { required: true } } }
  field {
    name: "book_state" number: 2 type: TYPE_ENUM type_name: ".orders.v1.State"
    options { [buf.validate.field] { required: true } }
  }
  field { name: "reader" number: 3 type: TYPE_MESSAGE type_name: ".orders.v1.Reader" }
}
message_type { name: "Reader" field { name: "friend" number: 1 type: TYPE_MESSAGE type_name: ".orders.v1.Reader" } }
enum_type {
  name: "State"
  value { name: "STATE_UNSPECIFIED" number: 0 }
  value { name: "STATE_WAITING" number: 1 options {} }
  value { name: "STATE_APPROVED" number: 2 }
}
source_code_info { location { path: [5, 0, 2, 1] span: [1, 1, 1] leading_comments: " Nobody has decided.\n" } }`

// Whoever is asked for has one place in the answer, whatever else is there. A reader who has a friend
// who has a friend has an end too.
func TestTheWorkThatIsMeant(t *testing.T) {
	t.Parallel()
	file := &descriptorpb.FileDescriptorProto{}
	if err := prototext.Unmarshal([]byte(orders), file); err != nil {
		t.Fatal(err)
	}
	// There is no code in Go for our options.
	yes := func(option protowire.Number) []byte {
		return protowire.AppendVarint(protowire.AppendTag(nil, option, protowire.VarintType), 1)
	}
	next := protowire.AppendString(protowire.AppendTag(nil, options.GoesOnIn, protowire.BytesType), "GetOrder")
	methods := file.GetService()[0].GetMethod()
	methods[0].GetOptions().ProtoReflect().SetUnknown(append(yes(options.Tool), next...))
	methods[1].GetOptions().ProtoReflect().SetUnknown(yes(options.Tool))
	file.GetEnumType()[0].GetValue()[1].GetOptions().ProtoReflect().SetUnknown(yes(options.GoesOn))
	read, err := protodesc.FileOptions{AllowUnresolvable: true}.New(file, nil)
	if err != nil {
		t.Fatal(err)
	}
	work, err := workOf(read.Services().Get(0).Methods().Get(0))
	if err != nil {
		t.Fatal(err)
	}
	expected := goesOn{
		In:     "/orders.v1.OrdersService/GetOrder",
		Asks:   "order",
		Number: []string{"order", "orderId"},
		State:  []string{"order", "bookState"},
		While:  map[string]string{"STATE_WAITING": "Nobody has decided."},
		state:  work.state,
	}
	if !reflect.DeepEqual(*work, expected) {
		t.Errorf("expected: %+v\nsaid:     %+v", expected, *work)
	}
}
