package description

import (
	"encoding/json"
	"testing"

	"google.golang.org/protobuf/encoding/prototext"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/timestamppb"

	"github.com/amsokol/unisono/protoc/options"
)

// A service without any tool.
const decisions = `
name: "orders.proto" package: "orders.v1" syntax: "editions" edition: EDITION_2024
dependency: "google/protobuf/timestamp.proto" option_dependency: "buf/validate/validate.proto"
service {
  name: "OrdersService"
  method {
    name: "ListDecisions" input_type: ".orders.v1.ListRequest" output_type: ".orders.v1.ListResponse"
    options { idempotency_level: NO_SIDE_EFFECTS }
  }
}
message_type {
  name: "ListRequest"
  field { name: "after" number: 1 type: TYPE_STRING }
  field { name: "limit" number: 2 type: TYPE_INT32 options { [buf.validate.field] { int32 { lte: 7 } } } }
}
message_type {
  name: "ListResponse"
  field { name: "events" number: 1 label: LABEL_REPEATED type: TYPE_MESSAGE type_name: ".orders.v1.Decision" }
  field { name: "mark" number: 2 type: TYPE_STRING options { [buf.validate.field] { required: true } } }
}
message_type {
  name: "Decision"
  field { name: "event_id" number: 1 type: TYPE_STRING options { [buf.validate.field] { required: true } } }
  field {
    name: "happened_at" number: 2 type: TYPE_MESSAGE type_name: ".google.protobuf.Timestamp"
    options { [buf.validate.field] { required: true } }
  }
}
source_code_info { location { path: [6, 0] span: [1, 1, 1] leading_comments: " A person decides.\n" } }`

// anAgentIsTold gives what an agent is told of a service that tells the event order.decided.
func anAgentIsTold(t *testing.T, isForAgents bool) (list struct {
	Services []service
	Tools    []tool
	Events   []event
}, written string,
) {
	t.Helper()
	file := &descriptorpb.FileDescriptorProto{}
	if err := prototext.Unmarshal([]byte(decisions), file); err != nil {
		t.Fatal(err)
	}
	said := protowire.AppendString(protowire.AppendTag(nil, 1, protowire.BytesType), "order.decided")
	said = protowire.AppendBytes(protowire.AppendTag(nil, options.Tells, protowire.BytesType), said)
	said = protowire.AppendVarint(protowire.AppendTag(said, options.Event, protowire.VarintType), protowire.EncodeBool(isForAgents))
	file.GetService()[0].GetMethod()[0].GetOptions().ProtoReflect().SetUnknown(said)
	written = generated(t, file, timestamppb.File_google_protobuf_timestamp_proto)["mcp"]
	if err := json.Unmarshal([]byte(written), &list); err != nil {
		t.Fatal(err)
	}
	return list, written
}

// An agent is told what a service is for also when it can only hear of something there.
func TestAServiceThatOnlyTellsEvents(t *testing.T) {
	list, written := anAgentIsTold(t, true)
	if len(list.Services) != 1 || list.Services[0].Instructions != "A person decides." || len(list.Tools) != 0 {
		t.Errorf("the service is not told of: %s", written)
	}
	if len(list.Events) != 1 || list.Events[0].Name != "order.decided" || list.Events[0].Meta.Limit != 7 {
		t.Errorf("the event is not told of: %s", written)
	}
}

// Neither of the event, nor of the service, which has nothing else for it.
func TestAnAgentIsNotToldOfAnEventForOthers(t *testing.T) {
	if list, written := anAgentIsTold(t, false); len(list.Services)+len(list.Tools)+len(list.Events) != 0 {
		t.Errorf("an agent is told of it: %s", written)
	}
}

// An agent would have to say how many events come at once, if it stood among what is needed.
func TestWithout(t *testing.T) {
	for _, one := range []struct{ of, left string }{
		{
			`{"type":"object","properties":{"after":{},"limit":{},"shelf":{}},"required":["limit","shelf"]}`,
			`{"type":"object","properties":{"shelf":{}},"required":["shelf"]}`,
		},
		{`{"properties":{"after":{},"limit":{}},"required":["limit"]}`, `{"properties":{}}`},
		{`{"properties":{"limit":{}}}`, `{"properties":{}}`},
	} {
		schema := newSchema()
		if err := json.Unmarshal([]byte(one.of), schema); err != nil {
			t.Fatal(err)
		}
		if err := without(schema, afterField, limitField); err != nil {
			t.Fatal(err)
		}
		left, err := json.Marshal(schema)
		if err != nil {
			t.Fatal(err)
		}
		if string(left) != one.left {
			t.Errorf("of %s is left %s", one.of, left)
		}
	}
}
