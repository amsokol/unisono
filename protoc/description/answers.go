package description

import (
	"fmt"
	"slices"
	"strings"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/protovalidate"
	openapiv3 "github.com/google/gnostic/openapiv3"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"
)

// A service may be newer than the description that its caller has, and what is newer in an answer
// breaks no client that is told to expect it. So a field with an enum is described as a string, whose
// known values are named, and nothing is said against other fields. What is asked stays strict: the
// caller knows what they send.

// What is said of answers beyond the contract, by the full names of messages and fields.
type answerNotes struct {
	schemas map[protoreflect.FullName]*openapiv3.Schema
	// What stands after the comment of a field.
	comments map[protoreflect.FullName]string
}

// openAnswers says it of all that the methods answer with.
func openAnswers(methods []protoreflect.MethodDescriptor) (answerNotes, error) {
	notes := answerNotes{map[protoreflect.FullName]*openapiv3.Schema{}, map[protoreflect.FullName]string{}}
	for _, method := range methods {
		if err := notes.open(method.Output()); err != nil {
			return notes, err
		}
	}
	return notes, nil
}

func (n answerNotes) open(message protoreflect.MessageDescriptor) error {
	if _, done := n.schemas[message.FullName()]; done {
		return nil
	}
	// The converter forbids other fields, and takes it back when a note has nothing to say of them.
	n.schemas[message.FullName()] = &openapiv3.Schema{AdditionalProperties: &openapiv3.AdditionalPropertiesItem{}}
	for i := range message.Fields().Len() {
		field := message.Fields().Get(i)
		rules, err := protovalidate.ResolveFieldRules(field)
		if err != nil {
			return fmt.Errorf("%s: %w", field.FullName(), err)
		}
		// The field itself, or each item of a list, or each value of a map.
		one, rules := field, heeded(rules)
		if field.IsMap() {
			one, rules = field.MapValue(), heeded(rules.GetMap().GetValues())
		} else if field.IsList() {
			rules = heeded(rules.GetRepeated().GetItems())
		}
		if one.Message() != nil {
			if err := n.open(one.Message()); err != nil {
				return err
			}
		}
		// Google's own enum is the null of JSON.
		if one.Enum() == nil || one.Enum().FullName() == "google.protobuf.NullValue" {
			continue
		}
		if rules.GetEnum().HasConst() || len(rules.GetEnum().GetIn()) > 0 {
			// The contract itself says which values it has, so no other one comes.
			continue
		}
		note := &openapiv3.Schema{Type: "string", Nullable: field.HasOptionalKeyword()}
		if field.IsList() {
			note = &openapiv3.Schema{Items: &openapiv3.ItemsItem{SchemaOrReference: []*openapiv3.SchemaOrReference{
				{Oneof: &openapiv3.SchemaOrReference_Schema{Schema: note}},
			}}}
		}
		n.schemas[one.FullName()] = note
		n.comments[field.FullName()] = knownValues(one.Enum(), rules.GetEnum().GetNotIn())
	}
	return nil
}

// rulesOf gives the rules of a field that are heeded.
func rulesOf(field protoreflect.FieldDescriptor) (*validate.FieldRules, error) {
	rules, err := protovalidate.ResolveFieldRules(field)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", field.FullName(), err)
	}
	return heeded(rules), nil
}

// heeded gives the rules, or none when they are switched off.
func heeded(rules *validate.FieldRules) *validate.FieldRules {
	if rules.GetIgnore() == validate.Ignore_IGNORE_ALWAYS {
		return nil
	}
	return rules
}

// knownValues names the values of an enum, without those that never come and the one that says nothing.
func knownValues(of protoreflect.EnumDescriptor, never []int32) string {
	var names []string
	for i := range of.Values().Len() {
		value := of.Values().Get(i)
		if !saysNothing(value) && !slices.Contains(never, int32(value.Number())) {
			names = append(names, string(value.Name()))
		}
	}
	return "Known values: " + strings.Join(names, ", ") + ". A newer service may give others."
}

// saysNothing tells the value that stands for none.
func saysNothing(value protoreflect.EnumValueDescriptor) bool {
	return value.Number() == 0 && strings.HasSuffix(string(value.Name()), "_UNSPECIFIED")
}

// on puts the notes where the converter reads them: into the options of OpenAPI at a message and all
// that is in it, and into the comments.
func (n answerNotes) on(file *descriptorpb.FileDescriptorProto) {
	const (
		messageOfFile    = 4
		messageOfMessage = 3
		fieldOfMessage   = 2
	)
	var visit func(protoreflect.FullName, []int32, *descriptorpb.DescriptorProto)
	visit = func(in protoreflect.FullName, path []int32, message *descriptorpb.DescriptorProto) {
		name := in.Append(protoreflect.Name(message.GetName()))
		if note, known := n.schemas[name]; known {
			if message.Options == nil {
				message.Options = &descriptorpb.MessageOptions{}
			}
			say(message.Options, openapiv3.E_Schema, note)
		}
		for i, field := range message.GetField() {
			name := name.Append(protoreflect.Name(field.GetName()))
			if note, known := n.schemas[name]; known {
				if field.Options == nil {
					field.Options = &descriptorpb.FieldOptions{}
				}
				say(field.Options, openapiv3.E_Property, note)
			}
			if told, known := n.comments[name]; known {
				addToComment(file, append(slices.Clone(path), fieldOfMessage, int32(i)), told)
			}
		}
		for i, nested := range message.GetNestedType() {
			visit(name, append(slices.Clone(path), messageOfMessage, int32(i)), nested)
		}
	}
	for i, message := range file.GetMessageType() {
		visit(protoreflect.FullName(file.GetPackage()), []int32{messageOfFile, int32(i)}, message)
	}
}

// say puts a note into an option. What the contract itself says there stays.
func say(options proto.Message, option protoreflect.ExtensionType, note *openapiv3.Schema) {
	note = proto.CloneOf(note)
	proto.Merge(note, proto.GetExtension(options, option).(*openapiv3.Schema))
	proto.SetExtension(options, option, note)
}

// addToComment adds a paragraph to the comment of what stands at a path of the file.
func addToComment(file *descriptorpb.FileDescriptorProto, path []int32, told string) {
	all := file.GetSourceCodeInfo().GetLocation()
	i := slices.IndexFunc(all, func(at *descriptorpb.SourceCodeInfo_Location) bool { return slices.Equal(at.GetPath(), path) })
	if i < 0 {
		// It has no comment.
		at := &descriptorpb.SourceCodeInfo_Location{Path: path, Span: []int32{0, 0, 0}, LeadingComments: &told}
		file.SourceCodeInfo = &descriptorpb.SourceCodeInfo{Location: append(all, at)}
		return
	}
	last := &all[i].LeadingComments
	if all[i].GetTrailingComments() != "" {
		last = &all[i].TrailingComments
	}
	above := ""
	if *last != nil {
		above = strings.TrimRight(**last, "\n") + "\n\n"
	}
	*last = proto.String(above + told)
}
