package unisono

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"unicode/utf8"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/protovalidate"
	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// answers holds every answer against the limits of the contract, but those of a stream. It stands next to the logic, so
// nobody gets one that breaks them, and the work can still be undone.
func (p *Program) answers(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		if p.methods[spec.Procedure].streams {
			return next(ctx, spec, stream)
		}
		return next(ctx, spec, &answer{stream, ctx, spec.Procedure})
	}
}

type answer struct {
	connect.ServerStream

	ctx    context.Context //nolint:containedctx // It lives as long as its call.
	method string
}

func (a *answer) Send(message any) error {
	if why := broken(message); why != "" {
		slog.ErrorContext(a.ctx, "an answer breaks the contract",
			"part", "unisono/limits", "method", a.method, "why", why)
		return connect.NewError(connect.CodeInternal, "The answer breaks the contract.")
	}
	return a.ServerStream.Send(message)
}

// broken says which rules a message breaks, and "" when it is as the contract has it.
func broken(message any) string {
	read, isMessage := message.(proto.Message)
	if !isMessage {
		return fmt.Sprintf("it is no message of proto but %T", message)
	}
	// Go keeps any bytes in a string, and proto does not.
	if place := notText(read.ProtoReflect()); place != nil {
		return strings.Join(place, ".") + ": no UTF-8"
	}
	err := validated(read)
	if err == nil {
		return ""
	}
	if wrong := (*protovalidate.ValidationError)(nil); errors.As(err, &wrong) {
		return rules(wrong)
	}
	return "a rule cannot be applied to it"
}

// small is how large a message may be, in bytes, of which all is told that is wrong. What a rule has against a field
// takes some hundred times as much memory as the field can, so a list of 4 MB would take more than a gigabyte.
const small = 16 * 1024

// validated holds a message against the rules of the contract. Of a large one that breaks them the error has only
// the first.
func validated(message proto.Message) error {
	err := protovalidate.Validate(message, protovalidate.WithFailFast())
	if wrong := (*protovalidate.ValidationError)(nil); errors.As(err, &wrong) && proto.Size(message) <= small {
		return protovalidate.Validate(message)
	}
	return err
}

// logged is how many of them stand in a line of the log, however many are broken.
const logged = 10

// rules gives `books[2].title: string.max_len`. Never a value, and never the message of a rule: some of them
// quote it.
func rules(wrong *protovalidate.ValidationError) string {
	var said []string
	for _, one := range wrong.Violations {
		if len(said) == logged {
			said = append(said, fmt.Sprintf("and %d more", len(wrong.Violations)-logged))
			break
		}
		rule := one.Proto.GetRuleId()
		// A rule for the whole message has no field.
		if place := placeOf(one.Proto.GetField()); place != "" {
			rule = place + ": " + rule
		}
		said = append(said, rule)
	}
	return strings.Join(said, "; ")
}

// placeOf is where the field is, for the log: a key of a map comes from whoever calls, so it is left out.
func placeOf(path *validate.FieldPath) string {
	names := make([]string, 0, len(path.GetElements()))
	for _, element := range path.GetElements() {
		name := element.GetFieldName()
		switch {
		case element.HasIndex():
			name = fmt.Sprintf("%s[%d]", name, element.GetIndex())
		case element.HasSubscript():
			name += "[…]"
		}
		names = append(names, name)
	}
	return strings.Join(names, ".")
}

// notText is the place of a string that is not written in UTF-8, field by field, or nil: no protocol
// carries one.
func notText(message protoreflect.Message) (place []string) {
	message.Range(func(field protoreflect.FieldDescriptor, value protoreflect.Value) bool {
		name := string(field.Name())
		switch {
		case field.IsMap():
			name += "[…]"
			value.Map().Range(func(key protoreflect.MapKey, value protoreflect.Value) bool {
				if place = notTextIn(field.MapKey(), key.Value()); place == nil {
					place = notTextIn(field.MapValue(), value)
				}
				return place == nil
			})
		case field.IsList():
			for index := 0; index < value.List().Len() && place == nil; index++ {
				if place = notTextIn(field, value.List().Get(index)); place != nil {
					name += fmt.Sprintf("[%d]", index)
				}
			}
		default:
			place = notTextIn(field, value)
		}
		if place != nil {
			place = append([]string{name}, place...)
		}
		return place == nil
	})
	return place
}

// notTextIn looks at one value. An empty place is the value itself.
func notTextIn(field protoreflect.FieldDescriptor, value protoreflect.Value) []string {
	switch {
	case field.Message() != nil:
		return notText(value.Message())
	case field.Kind() == protoreflect.StringKind && !utf8.ValidString(value.String()):
		return []string{}
	default:
		return nil
	}
}
