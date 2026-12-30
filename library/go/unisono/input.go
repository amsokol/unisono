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
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// InputCheck is the extension that refuses an input which breaks a limit of the contract. What stands further
// inside in the list of the program sees only inputs that keep them all, and so does the logic, unless an
// extension in between puts another one in its place. A wrong input is no line in the log: its error names the
// fields and the rules, and [LogCalls] can write them. Of an input of more than 16 KiB it names only the first.
func InputCheck() Extension { return inputCheck{} }

type inputCheck struct{ BaseExtension }

func (inputCheck) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{validate.E_Field, validate.E_Message, validate.E_Oneof}
}

func (inputCheck) InterceptUnary(ctx context.Context, call *Call, request proto.Message, next Next) (proto.Message, error) {
	err := validated(request)
	if err == nil {
		return next(ctx, request)
	}
	if wrong := (*protovalidate.ValidationError)(nil); errors.As(err, &wrong) {
		return nil, wrongInput(wrong)
	}
	slog.ErrorContext(ctx, "an input cannot be checked", "part", "unisono/limits", "method", call.Path)
	return nil, connect.NewError(connect.CodeInternal, "The input cannot be checked.")
}

// wrongFields says which fields of an input are wrong, and which rules they break. It goes along with the error
// and never leaves the program.
type wrongFields string

func (w wrongFields) Error() string { return string(w) }

// told is how many bytes tell a caller what is wrong. Over gRPC all of it goes as headers, once as a text and
// once more with the details, and many clients take no more than 8 KiB of them.
const told = 2048

// longest is how many characters of a key of a map there are, and of what a rule says: both can come from
// whoever calls, and be as long as they like.
const longest = 100

func wrongInput(wrong *protovalidate.ValidationError) *connect.Error {
	said, room := &validate.Violations{}, told
	var texts []string
	for _, violation := range wrong.Violations {
		one := shortened(violation.Proto)
		text := one.GetMessage()
		// A rule for the whole message has no field.
		if place := protovalidate.FieldPathString(one.GetField()); place != "" {
			text = place + ": " + text
		}
		size := len(text) + proto.Size(one)
		if size > room && len(texts) > 0 {
			texts = append(texts, fmt.Sprintf("and %d more", len(wrong.Violations)-len(texts)))
			break
		}
		room -= size
		texts, said.Violations = append(texts, text), append(said.Violations, one)
	}
	err := connect.NewError(connect.CodeInvalidArgument, strings.Join(texts, "; ")).WithCause(wrongFields(rules(wrong)))
	if detail, broken := connectproto.NewErrorDetail(said); broken == nil {
		err = err.WithDetail(detail)
	}
	return err
}

func shortened(violation *validate.Violation) *validate.Violation {
	short := proto.CloneOf(violation)
	short.SetMessage(cut(short.GetMessage()))
	for _, element := range short.GetField().GetElements() {
		if element.HasStringKey() {
			element.SetStringKey(cut(element.GetStringKey()))
		}
	}
	return short
}

func cut(text string) string {
	if utf8.RuneCountInString(text) <= longest {
		return text
	}
	return string([]rune(text)[:longest]) + "…"
}
