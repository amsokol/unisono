package connectmcp

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	"errors"
	"fmt"
	"io"
	"strings"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
)

// JSONCodec reads and writes JSON as Connect does, but for one thing: it refuses a name that an enum does not
// have. The codec of Connect passes that over as it does a field that is not known. The method then takes the
// field for one that nobody has set, and answers another question.
//
// A server takes it for all protocols that Connect has by itself:
// `connecthttp.WithCodecs(connectproto.NewBinaryCodec(), connectmcp.JSONCodec())`. What comes over MCP is
// read by it always.
func JSONCodec() connect.Codec { return fromPrograms }

// jsonCodec is that of Connect. Strict tells whether a field that is not known is refused too.
type jsonCodec struct {
	*connectproto.JSONCodec

	strict bool
}

// Whoever calls may be a newer program, so a field that is not known is passed over. An agent has just read
// the schema, so for it the field is a mistake, and the answer would be one to another question.
var fromPrograms, fromAgents = jsonCodec{connectproto.NewJSONCodec(), false}, jsonCodec{connectproto.NewJSONCodec(), true}

// UnmarshalRead reads a message.
func (c jsonCodec) UnmarshalRead(ctx context.Context, from io.Reader, message any) error {
	into, isMessage := message.(proto.Message)
	if !isMessage {
		return fmt.Errorf("%w: got %T", connectproto.ErrNotProtoMessage, message)
	}
	text, err := io.ReadAll(from)
	if err != nil {
		return err
	}
	if len(text) == 0 {
		return c.JSONCodec.UnmarshalRead(ctx, bytes.NewReader(nil), message)
	}
	// Nearly always all names are known, and then nothing has to be looked for.
	err = protojson.Unmarshal(text, into)
	if err != nil && !c.strict {
		err = c.UnmarshalOptions.Unmarshal(text, into)
		if err == nil {
			err = passedOver(text, into.ProtoReflect().Descriptor())
		}
	}
	if err != nil {
		return errors.New(shortened(err.Error()))
	}
	return nil
}

// passedOver tells of a name that its enum does not have, in JSON that was read as such a message.
func passedOver(text []byte, message protoreflect.MessageDescriptor) error {
	return (&names{text, newReader(text)}).inMessage(message)
}

// names goes through a text and keeps nothing of it: what stands in a field that is not known comes from anybody, and
// may be made to take a hundred times its size.
type names struct {
	text []byte
	*jsontext.Decoder
}

// newReader takes all that protojson takes, which lets a field that is not known have a name twice.
func newReader(text []byte) *jsontext.Decoder {
	return jsontext.NewDecoder(bytes.NewBuffer(text), jsontext.AllowDuplicateNames(true))
}

const inAny = "google.protobuf.Any"

func (n *names) inMessage(message protoreflect.MessageDescriptor) error {
	if n.PeekKind() != '{' {
		// Such as a time, which is a text.
		return n.SkipValue()
	}
	isAny := message.FullName() == inAny
	if isAny {
		kind, err := protoregistry.GlobalTypes.FindMessageByURL(n.typeAhead())
		if err != nil {
			// An empty one names no type, and one that nobody knows was refused before.
			return n.SkipValue()
		}
		message = kind.Descriptor()
	}
	if message.FullName() == "google.protobuf.Value" {
		// It holds any JSON, and what looks there like a field is none.
		return n.SkipValue()
	}
	if _, err := n.ReadToken(); err != nil {
		return err
	}
	for n.PeekKind() != '}' {
		read, err := n.ReadToken()
		if err != nil {
			return err
		}
		name := read.String()
		field := fieldOf(message, name)
		switch {
		case isAny && message.FullName() == inAny && name == "value":
			// It is the Any inside, and not the bytes that the contract calls so.
			err = n.inMessage(message)
		case field == nil:
			err = n.SkipValue()
		default:
			err = n.inField(field)
		}
		if err != nil {
			return err
		}
	}
	_, err := n.ReadToken()
	return err
}

// typeAhead is the `@type` in the object that comes next. It may stand anywhere there, so another reader looks for it.
func (n *names) typeAhead() string {
	rest := n.text[n.InputOffset():]
	ahead := newReader(rest[bytes.IndexByte(rest, '{'):])
	for _, err := ahead.ReadToken(); err == nil && ahead.PeekKind() == '"'; err = ahead.SkipValue() {
		if name, err := ahead.ReadToken(); err == nil && name.String() == "@type" {
			of, _ := ahead.ReadToken()
			return of.String()
		}
	}
	return ""
}

func fieldOf(message protoreflect.MessageDescriptor, name string) protoreflect.FieldDescriptor {
	if inside, is := strings.CutPrefix(name, "["); is {
		// The options of a contract are such fields.
		of, err := protoregistry.GlobalTypes.FindExtensionByName(protoreflect.FullName(strings.TrimSuffix(inside, "]")))
		if err != nil {
			return nil
		}
		return of.TypeDescriptor()
	}
	if field := message.Fields().ByJSONName(name); field != nil {
		return field
	}
	return message.Fields().ByTextName(name)
}

// inField looks at the one value of a field, or at each that stands in its list or its map.
func (n *names) inField(field protoreflect.FieldDescriptor) error {
	of, end := field, jsontext.Kind(0)
	switch kind := n.PeekKind(); {
	case field.IsMap() && kind == '{':
		of, end = field.MapValue(), '}'
	case field.IsList() && kind == '[':
		end = ']'
	default:
		return n.inValue(field, of)
	}
	if _, err := n.ReadToken(); err != nil {
		return err
	}
	for n.PeekKind() != end {
		if field.IsMap() {
			if _, err := n.ReadToken(); err != nil {
				return err
			}
		}
		if err := n.inValue(field, of); err != nil {
			return err
		}
	}
	_, err := n.ReadToken()
	return err
}

func (n *names) inValue(field, of protoreflect.FieldDescriptor) error {
	if of.Message() != nil {
		return n.inMessage(of.Message())
	}
	if of.Enum() == nil || n.PeekKind() != '"' {
		return n.SkipValue()
	}
	name, err := n.ReadToken()
	if err != nil {
		return err
	}
	if of.Enum().Values().ByName(protoreflect.Name(name.String())) == nil {
		return fmt.Errorf("the enum of the field %s has no %q", field.Name(), name.String())
	}
	return nil
}
