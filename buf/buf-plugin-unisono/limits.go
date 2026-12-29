package main

import (
	"context"
	"slices"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/bufplugin/check"
	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// checkInputLimits looks at every field that a caller sends, at any depth. A number and a bool are
// never long, and of a message the fields are looked at by themselves.
func checkInputLimits(_ context.Context, answer check.ResponseWriter, request check.Request) error {
	inputs := inputs{
		answer: answer,
		own:    map[string]bool{},
		seen:   map[protoreflect.FullName]bool{},
		said:   map[protoreflect.FullName]bool{},
	}
	for _, file := range request.FileDescriptors() {
		if !file.IsImport() {
			inputs.own[file.ProtoreflectFileDescriptor().Path()] = true
		}
	}
	for _, file := range request.FileDescriptors() {
		if file.IsImport() {
			continue
		}
		services := file.ProtoreflectFileDescriptor().Services()
		for i := range services.Len() {
			methods := services.Get(i).Methods()
			for j := range methods.Len() {
				if err := inputs.look(methods.Get(j).Input(), methods.Get(j)); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

type inputs struct {
	answer check.ResponseWriter
	// The files that whoever writes the contract can change.
	own map[string]bool
	// The messages that have been looked at, and the places where something is wrong.
	seen, said map[protoreflect.FullName]bool
}

// look goes through the fields of a message. What is wrong with one of another file is said at the
// place in our own that has led there.
func (i inputs) look(message protoreflect.MessageDescriptor, from protoreflect.Descriptor) error {
	if i.seen[message.FullName()] {
		return nil
	}
	i.seen[message.FullName()] = true
	for j := range message.Fields().Len() {
		field := message.Fields().Get(j)
		isOwn, at := i.own[field.ParentFile().Path()], from
		if isOwn {
			at = field
		}
		rules, err := protovalidate.ResolveFieldRules(field)
		if err != nil {
			return err
		}
		if why := whyEndless(field, rules, isOwn); why != "" && !i.said[at.FullName()] {
			i.said[at.FullName()] = true
			i.answer.AddAnnotation(
				check.WithMessagef("A caller can send %q as long as they like: %s.", field.FullName(), why),
				check.WithDescriptor(at),
			)
		}
		// Of a message that nobody checks no field is checked either: that is wrong with this one.
		if inner := one(field).message; inner != nil && wraps(inner) == nil && !isUnchecked(field, rules) {
			if err := i.look(inner, at); err != nil {
				return err
			}
		}
	}
	return nil
}

// value is what a field holds, an element of its list, or a key or a value of its map.
type value struct {
	kind    protoreflect.Kind
	message protoreflect.MessageDescriptor
}

func valueOf(field protoreflect.FieldDescriptor) value {
	return value{kind: field.Kind(), message: field.Message()}
}

// one gives what a field holds, or one of what it holds. Keys of a map are never messages.
func one(field protoreflect.FieldDescriptor) value {
	if field.IsMap() {
		return valueOf(field.MapValue())
	}
	return valueOf(field)
}

// wraps gives the field in a message such as google.protobuf.StringValue. The rules of the field that
// holds the message are for what is in it.
func wraps(message protoreflect.MessageDescriptor) protoreflect.FieldDescriptor {
	switch message.FullName() {
	case "google.protobuf.StringValue", "google.protobuf.BytesValue":
		return message.Fields().ByName("value")
	default:
		return nil
	}
}

func isIgnored(rules *validate.FieldRules) bool {
	return rules.GetIgnore() == validate.Ignore_IGNORE_ALWAYS
}

// isUnchecked says whether the rules inside of the messages of a field are switched off.
func isUnchecked(field protoreflect.FieldDescriptor, rules *validate.FieldRules) bool {
	return isIgnored(rules) ||
		field.IsList() && isIgnored(rules.GetRepeated().GetItems()) ||
		field.IsMap() && isIgnored(rules.GetMap().GetValues())
}

// whyEndless says why nothing limits a field, and what to do. Of a message only the length of a list
// or a map of them is meant: its fields are looked at by themselves.
func whyEndless(field protoreflect.FieldDescriptor, rules *validate.FieldRules, isOwn bool) string {
	isMany := field.IsList() || field.IsMap()
	switch {
	case isIgnored(rules) && isMany, isUnchecked(field, rules) && canBeLong(one(field), nil),
		field.IsMap() && isIgnored(rules.GetMap().GetKeys()) && isLong(field.MapKey().Kind()):
		return "IGNORE_ALWAYS switches its limits off, and those inside of it"
	case isLimited(field, rules):
		return ""
	case isOwn:
		return "set a limit such as max_len, and max_items or max_pairs for how many"
	default:
		return "a contract that only imports its type cannot limit it, so take a type of your own"
	}
}

func isLimited(field protoreflect.FieldDescriptor, rules *validate.FieldRules) bool {
	switch {
	case field.IsMap():
		pairs := rules.GetMap()
		return pairs.HasMaxPairs() && oneIsLimited(valueOf(field.MapKey()), pairs.GetKeys()) &&
			oneIsLimited(valueOf(field.MapValue()), pairs.GetValues())
	case field.IsList():
		list := rules.GetRepeated()
		return list.HasMaxItems() && oneIsLimited(valueOf(field), list.GetItems())
	default:
		return oneIsLimited(valueOf(field), rules)
	}
}

// oneIsLimited asks for a longest length. A pattern may have one too, but nobody can see that.
func oneIsLimited(one value, rules *validate.FieldRules) bool {
	if one.message != nil {
		inner := wraps(one.message)
		return inner == nil || oneIsLimited(valueOf(inner), rules)
	}
	if one.kind == protoreflect.StringKind {
		text := rules.GetString()
		return text.HasConst() || len(text.GetIn()) > 0 || text.HasLen() || text.HasMaxLen() ||
			text.HasLenBytes() || text.HasMaxBytes() || text.GetUuid() || text.GetTuuid() || text.GetUlid() ||
			text.GetHostname() || text.GetIpv4() || text.GetIpv4WithPrefixlen() || text.GetIpv4Prefix()
	}
	if one.kind == protoreflect.BytesKind {
		bytes := rules.GetBytes()
		return bytes.HasConst() || len(bytes.GetIn()) > 0 || bytes.HasLen() || bytes.HasMaxLen() ||
			bytes.GetUuid() || bytes.GetIp() || bytes.GetIpv4() || bytes.GetIpv6()
	}
	return true
}

func isLong(kind protoreflect.Kind) bool {
	return kind == protoreflect.StringKind || kind == protoreflect.BytesKind
}

// canBeLong says whether anything in a value has no length of its own, at any depth.
func canBeLong(one value, above []protoreflect.FullName) bool {
	if one.message == nil {
		return isLong(one.kind)
	}
	if slices.Contains(above, one.message.FullName()) {
		return false
	}
	above = append(above, one.message.FullName())
	for i := range one.message.Fields().Len() {
		field := one.message.Fields().Get(i)
		if field.IsList() || field.IsMap() || canBeLong(valueOf(field), above) {
			return true
		}
	}
	return false
}
