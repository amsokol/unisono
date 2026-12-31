// Package weight tells before a message is read how much memory it will take. An empty message in a list has two bytes
// on its way, and in the memory as many as any other of its kind. Nothing in protobuf for Go limits that.
//
// It counts what a sender can have for next to nothing: messages, the entries of lists and maps, and that a text is
// there. What is in one takes as much as it has on its way. What cannot be read weighs nothing, because whoever reads
// it refuses it.
package weight

import (
	"bytes"
	"encoding/json/jsontext"
	"reflect"
	"slices"
	"strings"

	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
)

const (
	pointer = 8
	// text is what stands for one in a list, and bytes for those.
	text, bytesOf = 16, 24
	// wrapper is what holds the one value of a oneof.
	wrapper = 16
	// unknown is for a message of which the program has no code.
	unknown = 128
	// anything is what a value of JSON takes where the contract allows any: a message, what it holds, and its place. An
	// object or a list is one more message.
	anything, holder = 96, 64
	// aMap is what one takes beside its entries. The first of them brings room for so many.
	aMap, together = 56, 8
	// deepest is how far messages may stand in one another. protobuf reads no deeper.
	deepest = 10000
)

// scales begin with what a message may take, and end when nothing is left of it.
type scales struct {
	left  int
	sizes map[protoreflect.MessageDescriptor]int
}

func newScales(most int) scales {
	return scales{most, map[protoreflect.MessageDescriptor]int{}}
}

// message puts one on the scales, without what is in it.
func (s *scales) message(of protoreflect.MessageDescriptor) {
	size, known := s.sizes[of]
	if !known {
		size = unknown
		if kind, err := protoregistry.GlobalTypes.FindMessageByName(of.FullName()); err == nil {
			// Go gives memory in pieces of 16 bytes, but for the smallest.
			size = (int(reflect.TypeOf(kind.Zero().Interface()).Elem().Size()) + 15) &^ 15
		}
		s.sizes[of] = size
	}
	s.left -= size + pointer
}

// entry puts one of a map on the scales, before which there are so many. One that has grown is nearly half empty.
func (s *scales) entry(before, width int) {
	switch {
	case before == 0:
		s.left -= aMap + together*width
	case before >= together:
		s.left -= 2 * width
	}
}

func widthOfEntry(field protoreflect.FieldDescriptor) int {
	return width(field.MapKey()) + width(field.MapValue())
}

// isThere puts on the scales what tells an empty text from none.
func (s *scales) isThere(field protoreflect.FieldDescriptor) {
	switch {
	case field.ContainingOneof() != nil && !field.ContainingOneof().IsSynthetic():
		s.left -= wrapper
	case field.Kind() == protoreflect.StringKind && field.HasPresence():
		s.left -= text
	}
}

// width is what a value of the field takes in a list.
func width(field protoreflect.FieldDescriptor) int {
	switch field.Kind() {
	case protoreflect.BoolKind:
		return 1
	case protoreflect.EnumKind, protoreflect.Int32Kind, protoreflect.Sint32Kind, protoreflect.Uint32Kind,
		protoreflect.Fixed32Kind, protoreflect.Sfixed32Kind, protoreflect.FloatKind:
		return 4
	case protoreflect.Int64Kind, protoreflect.Sint64Kind, protoreflect.Uint64Kind,
		protoreflect.Fixed64Kind, protoreflect.Sfixed64Kind, protoreflect.DoubleKind:
		return 8
	case protoreflect.StringKind:
		return text
	case protoreflect.BytesKind:
		return bytesOf
	case protoreflect.MessageKind, protoreflect.GroupKind:
	}
	return pointer
}

// isFixed tells of a number that has as many bytes on its way as in the memory.
func isFixed(field protoreflect.FieldDescriptor) bool {
	return slices.Contains([]protoreflect.Kind{
		protoreflect.Fixed32Kind, protoreflect.Sfixed32Kind, protoreflect.FloatKind,
		protoreflect.Fixed64Kind, protoreflect.Sfixed64Kind, protoreflect.DoubleKind,
	}, field.Kind())
}

// ProtoExceeds tells whether such a message takes more than so many bytes when it is read as proto.
func ProtoExceeds(data []byte, of protoreflect.MessageDescriptor, most int) bool {
	scales := newScales(most)
	scales.inProto(data, of, deepest)
	return scales.left < 0
}

// inProto goes through the fields of a message, and gives what comes after the end of a group. It is empty when the
// rest cannot be read, or need not.
func (s *scales) inProto(data []byte, of protoreflect.MessageDescriptor, depth int) []byte {
	var entries map[protowire.Number]int
	for len(data) > 0 && s.left >= 0 && depth > 0 {
		number, form, read := protowire.ConsumeTag(data)
		if read < 0 {
			return nil
		}
		data = data[read:]
		if form == protowire.EndGroupType {
			return data
		}
		field := of.Fields().ByNumber(number)
		if field == nil && of.ExtensionRanges().Has(number) {
			if known, err := protoregistry.GlobalTypes.FindExtensionByNumber(of.FullName(), number); err == nil {
				field = known.TypeDescriptor()
			}
		}
		if form == protowire.StartGroupType && field != nil && field.Message() != nil {
			// Its end is found on the way. To look for it first would take the time of the depth.
			s.message(field.Message())
			data = s.inProto(data, field.Message(), depth-1)
			continue
		}
		if read = protowire.ConsumeFieldValue(number, form, data); read < 0 {
			return nil
		}
		if field != nil {
			if field.IsMap() {
				if entries == nil {
					entries = map[protowire.Number]int{}
				}
				s.entry(entries[number], widthOfEntry(field))
				entries[number]++
			}
			s.inField(data[:read], form, field, depth)
		}
		data = data[read:]
	}
	return nil
}

func (s *scales) inField(value []byte, form protowire.Type, field protoreflect.FieldDescriptor, depth int) {
	s.isThere(field)
	inside, _ := protowire.ConsumeBytes(value)
	switch isBytes := form == protowire.BytesType; {
	case field.Message() != nil && isBytes:
		if !field.IsMap() {
			s.message(field.Message())
		}
		s.inProto(inside, field.Message(), depth-1)
	case field.IsList() && isBytes && field.Kind() != protoreflect.StringKind && field.Kind() != protoreflect.BytesKind:
		if isFixed(field) {
			s.left -= len(inside)
			return
		}
		for _, one := range inside {
			// Only the last byte of a number is so small.
			if one < 0x80 {
				s.left -= width(field)
			}
		}
	case field.IsList():
		s.left -= width(field)
	}
}

// JSONExceeds tells whether such a message takes more than so many bytes when it is read as JSON.
func JSONExceeds(text []byte, of protoreflect.MessageDescriptor, most int) bool {
	read := reader{newScales(most), jsontext.NewDecoder(bytes.NewBuffer(text), jsontext.AllowDuplicateNames(true))}
	// Whoever reads it says what is wrong with it.
	_ = read.inMessage(of)
	return read.left < 0
}

type reader struct {
	scales
	*jsontext.Decoder
}

// all goes through an object or a list and lets each read what is in it: the value, after its name if it has one.
func (r *reader) all(each func(name string) error) error {
	if _, err := r.ReadToken(); err != nil {
		return err
	}
	for r.left >= 0 {
		if next := r.PeekKind(); next == '}' || next == ']' {
			_, err := r.ReadToken()
			return err
		}
		name := ""
		if kind, _ := r.StackIndex(r.StackDepth()); kind == '{' {
			read, err := r.ReadToken()
			if err != nil {
				return err
			}
			name = read.String()
		}
		if err := each(name); err != nil {
			return err
		}
	}
	return nil
}

func (r *reader) inMessage(of protoreflect.MessageDescriptor) error {
	switch of.FullName() {
	case "google.protobuf.Any", "google.protobuf.Value", "google.protobuf.Struct", "google.protobuf.ListValue":
		return r.inAnything()
	}
	if r.PeekKind() != '{' {
		// Such as a time, which is a text.
		return r.SkipValue()
	}
	return r.all(func(name string) error {
		field := fieldOf(of, name)
		if field != nil {
			r.isThere(field)
		}
		switch kind := r.PeekKind(); {
		case field == nil:
			return r.SkipValue()
		case field.IsMap() && kind == '{':
			return r.entries(widthOfEntry(field), func() error { return r.inValue(field.MapValue()) })
		case field.IsList() && kind == '[':
			return r.all(func(string) error { r.left -= width(field); return r.inValue(field) })
		default:
			return r.inValue(field)
		}
	})
}

func (r *reader) inValue(field protoreflect.FieldDescriptor) error {
	if field.Message() == nil {
		return r.SkipValue()
	}
	r.message(field.Message())
	return r.inMessage(field.Message())
}

// entries goes through an object that becomes a map.
func (r *reader) entries(width int, each func() error) error {
	before := 0
	return r.all(func(string) error {
		r.entry(before, width)
		before++
		return each()
	})
}

// inAnything takes each value for one message, and what holds others for two. Those of an object are in a map.
func (r *reader) inAnything() error {
	r.left -= anything
	kind := r.PeekKind()
	if kind != '{' && kind != '[' {
		return r.SkipValue()
	}
	r.left -= holder
	if kind == '{' {
		return r.entries(text+pointer, r.inAnything)
	}
	return r.all(func(string) error { return r.inAnything() })
}

func fieldOf(message protoreflect.MessageDescriptor, name string) protoreflect.FieldDescriptor {
	if inside, isExtension := strings.CutPrefix(name, "["); isExtension {
		known, err := protoregistry.GlobalTypes.FindExtensionByName(protoreflect.FullName(strings.TrimSuffix(inside, "]")))
		if err != nil {
			return nil
		}
		return known.TypeDescriptor()
	}
	if field := message.Fields().ByJSONName(name); field != nil {
		return field
	}
	return message.Fields().ByTextName(name)
}
