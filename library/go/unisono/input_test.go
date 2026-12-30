package unisono

import (
	"errors"
	"runtime"
	"strconv"
	"strings"
	"testing"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/protovalidate"
	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/dynamicpb"
)

// wrongTitles is what a wrong input has against it, whose words and keys come from whoever has sent it.
func wrongTitles(many int, words string) *protovalidate.ValidationError {
	wrong := &protovalidate.ValidationError{}
	for index := range many {
		wrong.Violations = append(wrong.Violations, &protovalidate.Violation{Proto: validate.Violation_builder{
			Field: validate.FieldPath_builder{Elements: []*validate.FieldPathElement{
				validate.FieldPathElement_builder{FieldName: proto.String("titles"), StringKey: proto.String(strconv.Itoa(index) + words)}.Build(),
			}}.Build(),
			RuleId:  proto.String("string.max_len"),
			Message: proto.String("too long: " + words),
		}.Build()})
	}
	return wrong
}

// Over gRPC it goes as headers, and many clients take no more than 8 KiB of these.
func TestAnErrorStaysSmallWhateverACallerSends(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		many  int
		words string
		least int
	}{
		{1, "short", 1}, {300, "short", 10}, {1, strings.Repeat("я", 100_000), 1}, {20, strings.Repeat("я", 100_000), 2},
	} {
		input := wrongTitles(one.many, one.words)
		err := wrongInput(input)
		if len(err.Details()) != 1 {
			t.Fatalf("%d: %v", one.many, err)
		}
		said, broken := connectproto.UnmarshalErrorDetail(err.Details()[0])
		if broken != nil {
			t.Fatal(broken)
		}
		told := len(said.(*validate.Violations).GetViolations())
		if size := len(err.Message()) + len(err.Details()[0].Value); size > 2200 || told < one.least {
			t.Errorf("%d of %d are told in %d bytes", told, one.many, size)
		}
		texts := strings.Split(err.Message(), "; ")
		if told < one.many {
			if last := texts[len(texts)-1]; last != "and "+strconv.Itoa(one.many-told)+" more" {
				t.Errorf("%d of %d are told: %q", told, one.many, last)
			}
			texts = texts[:len(texts)-1]
		}
		if len(texts) != told || !strings.HasPrefix(texts[0], `titles["0`) || !strings.Contains(texts[0], "]: too long: ") {
			t.Errorf("%q", texts)
		}
		// What the program holds itself is not cut.
		if key := input.Violations[0].Proto.GetField().GetElements()[0].GetStringKey(); key != "0"+one.words {
			t.Errorf("%d", len(key))
		}
	}
}

// A wrong input comes from anybody. Every violation takes some hundred times as much memory as the two bytes that
// it can be made of, so of a large message only the first one is looked for.
func TestALargeWrongInputTakesNoMoreMemoryThanItIsLarge(t *testing.T) {
	short := &descriptorpb.FieldOptions{}
	proto.SetExtension(short, validate.E_Field, validate.FieldRules_builder{
		Repeated: validate.RepeatedRules_builder{
			Items: validate.FieldRules_builder{String: validate.StringRules_builder{MinLen: proto.Uint64(1)}.Build()}.Build(),
		}.Build(),
	}.Build())
	file, err := protodesc.NewFile(&descriptorpb.FileDescriptorProto{
		Name: proto.String("titles.proto"), Syntax: proto.String("proto3"), MessageType: []*descriptorpb.DescriptorProto{{
			Name: proto.String("Titles"), Field: []*descriptorpb.FieldDescriptorProto{{
				Name: proto.String("titles"), Number: proto.Int32(1), Options: short,
				Type: descriptorpb.FieldDescriptorProto_TYPE_STRING.Enum(), Label: descriptorpb.FieldDescriptorProto_LABEL_REPEATED.Enum(),
			}},
		}},
	}, nil)
	if err != nil {
		t.Fatal(err)
	}
	refused := func(many int) *connect.Error {
		titles := dynamicpb.NewMessage(file.Messages().Get(0))
		list := titles.Mutable(titles.Descriptor().Fields().Get(0)).List()
		for range many {
			list.Append(protoreflect.ValueOfString(""))
		}
		_, err := InputCheck().InterceptUnary(t.Context(), &Call{Path: "/library.Titles"}, titles, nil)
		return named(err)
	}
	if few := refused(3); few.Code() != connect.CodeInvalidArgument || strings.Count(few.Message(), "titles[") != 3 {
		t.Errorf("%v", few)
	}
	// The first time it also reads the rules.
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	many := refused(20_000)
	runtime.ReadMemStats(&after)
	if many.Code() != connect.CodeInvalidArgument || !strings.HasPrefix(many.Message(), "titles[0]: ") || strings.Contains(many.Message(), "titles[1]") {
		t.Errorf("%v", many)
	}
	if took := (after.TotalAlloc - before.TotalAlloc) / 1024; took > 4096 {
		t.Errorf("a message of 40 KB takes %d KB", took)
	}
}

func TestTheLogLearnsWhichFieldsAreWrongAndNothingThatStandsInThem(t *testing.T) {
	t.Parallel()
	const private = "somebody@example.test"
	err := wrongInput(wrongTitles(2, private))
	var wrong wrongFields
	if !errors.As(err, &wrong) || wrong != "titles[…]: string.max_len; titles[…]: string.max_len" {
		t.Errorf("%q", wrong)
	}
	if !strings.Contains(err.Message(), private) {
		t.Error("whoever has sent it hears less than is known")
	}
}
