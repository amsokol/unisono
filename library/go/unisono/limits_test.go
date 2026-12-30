package unisono

import (
	"strings"
	"testing"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/structpb"
)

// No contract of the example has a map, so this cannot be seen from outside.
func TestTheLogSaysWhichRulesAreBrokenAndNothingOfTheMessage(t *testing.T) {
	t.Parallel()
	const private = "somebody@example.test"
	wrong := &protovalidate.ValidationError{Violations: []*protovalidate.Violation{{Proto: validate.Violation_builder{
		RuleId: proto.String("shelf.full"), Message: proto.String(private),
	}.Build()}}}
	for index := range uint64(11) {
		wrong.Violations = append(wrong.Violations, &protovalidate.Violation{Proto: validate.Violation_builder{
			Field: validate.FieldPath_builder{Elements: []*validate.FieldPathElement{
				validate.FieldPathElement_builder{FieldName: proto.String("shelves"), StringKey: proto.String(private)}.Build(),
				validate.FieldPathElement_builder{FieldName: proto.String("books"), Index: &index}.Build(),
				validate.FieldPathElement_builder{FieldName: proto.String("title")}.Build(),
			}}.Build(),
			RuleId:  proto.String("string.max_len"),
			Message: proto.String(private + " is too long"),
		}.Build()})
	}
	said := strings.Split(rules(wrong), "; ")
	if len(said) != 11 || said[0] != "shelf.full" || said[9] != "shelves[…].books[8].title: string.max_len" || said[10] != "and 2 more" {
		t.Errorf("%q", said)
	}
	if strings.Contains(strings.Join(said, ""), private) {
		t.Error("it quotes the message")
	}
}

// Nor has it a list of texts.
func TestTheLogSaysWhereThereIsNoText(t *testing.T) {
	t.Parallel()
	const wrong = "Dracula \xff"
	list := func(texts ...string) *structpb.Value {
		values := &structpb.ListValue{}
		for _, text := range texts {
			values.Values = append(values.Values, structpb.NewStringValue(text))
		}
		return structpb.NewListValue(values)
	}
	for _, one := range []struct {
		message  proto.Message
		expected string
	}{
		{list("Dracula", "Emma"), ""},
		{list("Dracula", wrong, "Emma"), "list_value.values[1].string_value: no UTF-8"},
		{&structpb.Struct{Fields: map[string]*structpb.Value{"title": list("Emma")}}, ""},
		{&structpb.Struct{Fields: map[string]*structpb.Value{"title": list(wrong)}}, "fields[…].list_value.values[0].string_value: no UTF-8"},
		{&structpb.Struct{Fields: map[string]*structpb.Value{wrong: list("Emma")}}, "fields[…]: no UTF-8"},
	} {
		if said := broken(one.message); said != one.expected {
			t.Errorf("%q, and not %q", said, one.expected)
		}
	}
}
