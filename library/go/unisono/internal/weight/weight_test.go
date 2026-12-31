package weight_test

import (
	"bytes"
	"fmt"
	"math"
	"runtime"
	"strings"
	"testing"
	"time"

	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/known/anypb"
	"google.golang.org/protobuf/types/known/fieldmaskpb"
	"google.golang.org/protobuf/types/known/structpb"

	problemv1 "github.com/amsokol/unisono/library/go/generated/unisono/problem/v1"
	"github.com/amsokol/unisono/library/go/unisono/internal/weight"
)

// weighs finds out by halves how much a message takes, by what is asked of it.
func weighs(exceeds func(most int) bool) int {
	low, high := 0, 1<<24
	for low < high {
		if middle := (low + high) / 2; exceeds(middle) {
			low = middle + 1
		} else {
			high = middle
		}
	}
	return low
}

// takes is what is kept in the memory of what this reads.
func takes(t *testing.T, read func() (proto.Message, error)) int {
	t.Helper()
	var before, after runtime.MemStats
	// The second time what is kept for later goes too.
	runtime.GC()
	runtime.GC()
	runtime.ReadMemStats(&before)
	message, err := read()
	if err != nil {
		t.Fatal(err)
	}
	runtime.GC()
	runtime.GC()
	runtime.ReadMemStats(&after)
	runtime.KeepAlive(message)
	// What it reads stays too, or it would be missing in the difference.
	runtime.KeepAlive(read)
	return int(after.HeapAlloc) - int(before.HeapAlloc)
}

// So many that what else happens in the program does not count beside them, and that a list which has grown to them has
// little room left.
const many = 5_000

func list(of string) string { return "[" + strings.Repeat(of+",", many-1) + of + "]" }

// What is said may be more than what is kept, because more is taken while it is read. It may be a little less too: a list
// that has grown has some room left.
func TestAMessageTakesAboutWhatIsSaid(t *testing.T) {
	// Texts are not weighed. These have a length at which one takes as many bytes of the memory as it has, also when the
	// detector of races looks at it.
	const length = 16
	names, entries := make([]string, many), map[string]*structpb.Value{}
	for number := range names {
		names[number] = fmt.Sprintf("%0*d", length, number)
		entries[names[number]] = structpb.NewStringValue("")
	}
	texts := map[string]int{"texts": many * length, "entries": many * length}
	object := func(entries int) *structpb.Value {
		fields := map[string]*structpb.Value{}
		for number := range entries {
			// So short a text takes no memory of its own.
			fields[string(rune('a'+number))] = structpb.NewBoolValue(true)
		}
		return structpb.NewStructValue(&structpb.Struct{Fields: fields})
	}
	for name, message := range map[string]proto.Message{
		"messages": &descriptorpb.FileDescriptorProto{MessageType: filled(&descriptorpb.DescriptorProto{})},
		"messages in messages": &descriptorpb.FileDescriptorProto{MessageType: []*descriptorpb.DescriptorProto{
			{NestedType: []*descriptorpb.DescriptorProto{{Field: filled(&descriptorpb.FieldDescriptorProto{})}}},
		}},
		"texts":      &fieldmaskpb.FieldMask{Paths: names},
		"numbers":    &descriptorpb.SourceCodeInfo_Location{Path: make([]int32, 40*many)},
		"any values": &structpb.ListValue{Values: filled(structpb.NewStringValue(""))},
		"entries":    &structpb.Struct{Fields: entries},
		"empty texts": &descriptorpb.UninterpretedOption{Name: filled(
			&descriptorpb.UninterpretedOption_NamePart{NamePart: proto.String(""), IsExtension: proto.Bool(false)},
		)},
		"empty objects":           &structpb.ListValue{Values: filled(object(0))},
		"empty lists":             &structpb.ListValue{Values: filled(structpb.NewListValue(&structpb.ListValue{}))},
		"objects with one entry":  &structpb.ListValue{Values: filled(object(1))},
		"objects with eight":      &structpb.ListValue{Values: filled(object(8))[:many/8]},
		"objects with nine":       &structpb.ListValue{Values: filled(object(9))[:many/9]},
		"objects with twenty-six": &structpb.ListValue{Values: filled(object(26))[:many/26]},
	} {
		of := message.ProtoReflect().Descriptor()
		data, err := proto.Marshal(message)
		if err != nil {
			t.Fatal(err)
		}
		read := func() (proto.Message, error) {
			into := message.ProtoReflect().New().Interface()
			return into, proto.Unmarshal(data, into)
		}
		said, really := weighs(func(most int) bool { return weight.ProtoExceeds(data, of, most) }), takes(t, read)-texts[name]
		if said < really*4/5 || said > really*3/2 {
			t.Errorf("%s in proto: %d bytes are said and %d taken", name, said, really)
		}
		if name == "texts" {
			// It is one text in JSON.
			continue
		}
		written, err := protojson.Marshal(message)
		if err != nil {
			t.Fatal(err)
		}
		said = weighs(func(most int) bool { return weight.JSONExceeds(written, of, most) })
		if said < really*4/5 || said > really*3/2 {
			t.Errorf("%s in JSON: %d bytes are said and %d taken", name, said, really)
		}
	}
}

func filled[Message any](with Message) []Message {
	all := make([]Message, many)
	for number := range all {
		all[number] = with
	}
	return all
}

// Numbers of a fixed length have as many bytes in the memory as on their way, whatever is in them.
func TestNumbersOfAFixedLengthWeighWhatTheyHave(t *testing.T) {
	numbers := func(name string, number int32, kind descriptorpb.FieldDescriptorProto_Type) *descriptorpb.FieldDescriptorProto {
		return &descriptorpb.FieldDescriptorProto{
			Name: &name, Number: &number, Type: &kind, Label: descriptorpb.FieldDescriptorProto_LABEL_REPEATED.Enum(),
		}
	}
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("measures.proto"), Syntax: proto.String("proto3"),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Measures"),
			Field: []*descriptorpb.FieldDescriptorProto{
				numbers("a", 1, descriptorpb.FieldDescriptorProto_TYPE_DOUBLE), numbers("b", 2, descriptorpb.FieldDescriptorProto_TYPE_FIXED64),
				numbers("c", 3, descriptorpb.FieldDescriptorProto_TYPE_SFIXED64), numbers("d", 4, descriptorpb.FieldDescriptorProto_TYPE_FLOAT),
				numbers("e", 5, descriptorpb.FieldDescriptorProto_TYPE_FIXED32), numbers("f", 6, descriptorpb.FieldDescriptorProto_TYPE_SFIXED32),
			},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	of := file.Messages().Get(0)
	for number := range protowire.Number(6) {
		for _, each := range []byte{0, 0xff} {
			data := protowire.AppendBytes(protowire.AppendTag(nil, number+1, protowire.BytesType), bytes.Repeat([]byte{each}, 8*many))
			if said := weighs(func(most int) bool { return weight.ProtoExceeds(data, of, most) }); said != 8*many {
				t.Errorf("field %d with %x: %d", number+1, each, said)
			}
		}
	}
}

// Whoever reads them takes numbers in one piece also where the contract has them one by one.
func TestNumbersWeighTheSameHoweverTheyCome(t *testing.T) {
	message := &descriptorpb.FileDescriptorProto{}
	of := message.ProtoReflect().Descriptor()
	packed := protowire.AppendBytes(protowire.AppendTag(nil, 10, protowire.BytesType), make([]byte, many))
	if err := proto.Unmarshal(packed, message); err != nil || len(message.GetPublicDependency()) != many {
		t.Fatalf("%d numbers, %v", len(message.GetPublicDependency()), err)
	}
	for name, data := range map[string][]byte{"packed": packed, "one by one": bytes.Repeat([]byte{10 << 3, 0}, many)} {
		if said := weighs(func(most int) bool { return weight.ProtoExceeds(data, of, most) }); said != 4*many {
			t.Errorf("%s: %d", name, said)
		}
	}
}

// That a text is there, or which one of several, takes memory of its own.
func TestWhatIsThereWeighs(t *testing.T) {
	optional := func(name string, number, inOneof int32, kind descriptorpb.FieldDescriptorProto_Type) *descriptorpb.FieldDescriptorProto {
		return &descriptorpb.FieldDescriptorProto{
			Name: &name, Number: &number, Type: &kind, OneofIndex: &inOneof, Proto3Optional: proto.Bool(inOneof > 0),
		}
	}
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("there.proto"), Syntax: proto.String("proto3"),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("There"),
			Field: []*descriptorpb.FieldDescriptorProto{
				optional("a", 1, 0, descriptorpb.FieldDescriptorProto_TYPE_INT32), optional("b", 2, 0, descriptorpb.FieldDescriptorProto_TYPE_STRING),
				optional("c", 3, 1, descriptorpb.FieldDescriptorProto_TYPE_INT32), optional("d", 4, 2, descriptorpb.FieldDescriptorProto_TYPE_STRING),
				{Name: proto.String("e"), Number: proto.Int32(5), Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum()},
			},
			OneofDecl: []*descriptorpb.OneofDescriptorProto{{Name: proto.String("one")}, {Name: proto.String("_c")}, {Name: proto.String("_d")}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	of := file.Messages().Get(0)
	for number, one := range []struct {
		proto []byte
		json  string
		says  int
	}{
		{[]byte{1 << 3, 0}, `{"a": 0}`, 16},
		{[]byte{2<<3 | 2, 0}, `{"b": ""}`, 16},
		{[]byte{3 << 3, 0}, `{"c": 0}`, 0},
		{[]byte{4<<3 | 2, 0}, `{"d": ""}`, 16},
		{[]byte{5<<3 | 2, 0}, `{"e": ""}`, 0},
	} {
		if said := weighs(func(most int) bool { return weight.ProtoExceeds(one.proto, of, most) }); said != one.says {
			t.Errorf("field %d in proto: %d", number+1, said)
		}
		if said := weighs(func(most int) bool { return weight.JSONExceeds([]byte(one.json), of, most) }); said != one.says {
			t.Errorf("field %d in JSON: %d", number+1, said)
		}
	}
}

func TestEachEntryOfAMapWeighs(t *testing.T) {
	text := func(name string, number int32) *descriptorpb.FieldDescriptorProto {
		return &descriptorpb.FieldDescriptorProto{Name: &name, Number: &number, Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum()}
	}
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("shelves.proto"), Syntax: proto.String("proto3"),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Shelves"),
			Field: []*descriptorpb.FieldDescriptorProto{{
				Name: proto.String("names"), Number: proto.Int32(1), TypeName: proto.String(".Shelves.NamesEntry"),
				Type: descriptorpb.FieldDescriptorProto_TYPE_MESSAGE.Enum(), Label: descriptorpb.FieldDescriptorProto_LABEL_REPEATED.Enum(),
			}},
			NestedType: []*descriptorpb.DescriptorProto{{
				Name: proto.String("NamesEntry"), Options: &descriptorpb.MessageOptions{MapEntry: proto.Bool(true)},
				Field: []*descriptorpb.FieldDescriptorProto{text("key", 1), text("value", 2)},
			}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	// The first one brings room for eight, and from then on nearly half of it is empty.
	of, all := file.Messages().Get(0), 56+8*(16+16)+(many-8)*2*(16+16)
	inProto := bytes.Repeat([]byte{0x0a, 0x03, 0x0a, 0x01, 'a'}, many)
	if said := weighs(func(most int) bool { return weight.ProtoExceeds(inProto, of, most) }); said != all {
		t.Errorf("in proto: %d", said)
	}
	inJSON := []byte(`{"names":{` + strings.Repeat(`"a":"",`, many-1) + `"b":""}}`)
	if said := weighs(func(most int) bool { return weight.JSONExceeds(inJSON, of, most) }); said != all {
		t.Errorf("in JSON: %d", said)
	}
}

// A field that the contract does not have is passed over, and whatever is in it is not kept as messages.
func TestWhatIsNotReadWeighsNothing(t *testing.T) {
	of := (&descriptorpb.FileDescriptorProto{}).ProtoReflect().Descriptor()
	unknown := protowire.AppendTag(nil, 9999, protowire.BytesType)
	unknown = protowire.AppendBytes(unknown, bytes.Repeat([]byte{0x22, 0x00}, many))
	if weight.ProtoExceeds(unknown, of, 0) {
		t.Error("an unknown field weighs something in proto")
	}
	if text := `{"unknown": ` + list("{}") + `, "edition": "EDITION_2023"}`; weight.JSONExceeds([]byte(text), of, 0) {
		t.Error("an unknown field weighs something in JSON")
	}
	for _, broken := range []string{"", "\xff", "\x22\x05", "\x0b\x0b"} {
		if weight.ProtoExceeds([]byte(broken), of, 0) {
			t.Errorf("%q weighs something", broken)
		}
	}
	for _, broken := range []string{"", "[", `{"edition"`, `null`} {
		if weight.JSONExceeds([]byte(broken), of, 0) {
			t.Errorf("%q weighs something", broken)
		}
	}
}

// The extension of a contract is a field too, and an Any holds a message of which nobody has asked.
func TestWhatIsNoFieldOfTheMessageWeighsToo(t *testing.T) {
	options, texts := &descriptorpb.MethodOptions{}, make([]string, many)
	proto.SetExtension(options, problemv1.E_Problems, texts)
	of := options.ProtoReflect().Descriptor()
	data, err := proto.Marshal(options)
	if err != nil {
		t.Fatal(err)
	}
	if said := weighs(func(most int) bool { return weight.ProtoExceeds(data, of, most) }); said != many*16 {
		t.Errorf("an extension weighs %d in proto", said)
	}
	written := []byte(`{"[unisono.problem.v1.problems]": ` + list(`""`) + `, "[no.such.extension]": ` + list("{}") + `}`)
	if said := weighs(func(most int) bool { return weight.JSONExceeds(written, of, most) }); said != many*16 {
		t.Errorf("an extension weighs %d in JSON", said)
	}
	anyway := []byte(`{"@type": "a", "books": ` + list("{}") + `}`)
	if !weight.JSONExceeds(anyway, (&anypb.Any{}).ProtoReflect().Descriptor(), many*80) {
		t.Error("an Any weighs less than what it holds")
	}
}

// Whoever asks for it has read nothing yet, so it may not cost more than to read the message.
func TestMessagesInOneAnotherAreWeighedInTheirTime(t *testing.T) {
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("deep.proto"), Syntax: proto.String("editions"), Edition: descriptorpb.Edition_EDITION_2023.Enum(),
		MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Deep"),
			Field: []*descriptorpb.FieldDescriptorProto{{
				Name: proto.String("inside"), Number: proto.Int32(1), TypeName: proto.String(".Deep"),
				Type:    descriptorpb.FieldDescriptorProto_TYPE_MESSAGE.Enum(),
				Label:   descriptorpb.FieldDescriptorProto_LABEL_REPEATED.Enum(),
				Options: &descriptorpb.FieldOptions{Features: &descriptorpb.FeatureSet{MessageEncoding: descriptorpb.FeatureSet_DELIMITED.Enum()}},
			}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	groups, messages := file.Messages().Get(0), (&descriptorpb.DescriptorProto{}).ProtoReflect().Descriptor()
	begin, end := []byte{1<<3 | 3}, []byte{1<<3 | 4}
	beside := bytes.Repeat(append(bytes.Clone(begin), end...), many)
	if said := weighs(func(most int) bool { return weight.ProtoExceeds(beside, groups, most) }); said != many*(128+8) {
		t.Errorf("groups beside one another weigh %d", said)
	}
	// protobuf reads nothing so deep, and the stack of Go would end the program.
	const deep = 4 << 20
	if said := weighs(func(most int) bool { return weight.ProtoExceeds(bytes.Repeat(begin, deep), groups, most) }); said != 10_000*(128+8) {
		t.Errorf("groups in one another weigh %d", said)
	}
	if weight.ProtoExceeds(inOneAnother(deep/5), messages, 10_000*1000) {
		t.Error("messages in one another weigh more than are read")
	}
	if weight.JSONExceeds([]byte(strings.Repeat(`{"nestedType": [`, deep/16)), messages, 10_000*1000) {
		t.Error("messages in one another weigh more in JSON than are read")
	}
	// The end of each is looked for only once, so what lies in many of them takes about as long as what lies in one.
	takes := func(groupsAround int) time.Duration {
		half := append(bytes.Repeat(begin, groupsAround), bytes.Repeat([]byte{2 << 3, 0}, deep/8)...)
		least := time.Duration(math.MaxInt64)
		for range 3 {
			begun := time.Now()
			weight.ProtoExceeds(half, groups, math.MaxInt)
			least = min(least, time.Since(begun))
		}
		return least
	}
	if once, deeply := takes(1), takes(2_000); deeply > 10*once {
		t.Errorf("much in a group takes %s, and %s in 2000", once, deeply)
	}
}

// inOneAnother is a DescriptorProto in a DescriptorProto, so many times.
func inOneAnother(times int) []byte {
	// It is written from its end on.
	var turned []byte
	for range times {
		length := protowire.AppendVarint(nil, uint64(len(turned)))
		for at := len(length) - 1; at >= 0; at-- {
			turned = append(turned, length[at])
		}
		turned = append(turned, 3<<3|2)
	}
	data := make([]byte, len(turned))
	for at, one := range turned {
		data[len(turned)-1-at] = one
	}
	return data
}
