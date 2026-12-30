package unisono

import (
	"context"
	"io"
	"log/slog"
	"slices"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// around lets the extensions stand around a method, whichever way a call of it comes. connect-go reads a call
// only in the code of the method, inside of all interceptors. An extension that opens a transaction would
// open it there for a call that has not arrived. So the call is read here, before the work begins.
func (p *Program) around(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		info, _ := connect.CallInfoForServerContext(ctx)
		call := &Call{
			Method: p.methods[spec.Procedure], Path: spec.Procedure, Protocol: info.Protocol,
			Header: info.RequestHeader(), ResponseHeader: info.ResponseHeader(),
		}
		hasCome(ctx)
		followers := newFollowers(ctx, call.Path)
		said := orBroke(ctx, call.Path, func() error {
			return goesOut(ctx, call.Path, p.pass(ctx, call, followers, stream, func(ctx context.Context, stream connect.ServerStream) error {
				return next(ctx, spec, stream)
			}))
		})
		followers.ended(said)
		if said == nil {
			return nil
		}
		return said
	}
}

// orBroke does what the extensions do for a call. When one of them panics, that is a mistake of the program and
// ends the one call.
func orBroke(ctx context.Context, path string, do func() error) (said *connect.Error) {
	defer func() {
		if why := recover(); why != nil {
			logPanic(ctx, path)
			said = broke()
		}
	}()
	return named(do())
}

func broke() *connect.Error { return connect.NewError(connect.CodeInternal, "The call broke.") }

func (p *Program) pass(
	ctx context.Context, call *Call, followers *followers,
	stream connect.ServerStream, work func(context.Context, connect.ServerStream) error,
) error {
	ctx = p.follow(ctx, call, followers)
	ctx, err := p.enter(ctx, call)
	if err != nil {
		return err
	}
	request := call.Method.input.New().Interface()
	if err := stream.Receive(request); err != nil {
		return err
	}
	next := func(ctx context.Context, request proto.Message) (proto.Message, error) {
		held := &held{request: request}
		if err := work(ctx, held); err != nil {
			return nil, err
		}
		return held.answer, nil
	}
	for _, extension := range slices.Backward(p.extensions) {
		inside := next
		next = func(ctx context.Context, request proto.Message) (proto.Message, error) {
			return extension.InterceptUnary(ctx, call, request, inside)
		}
	}
	answer, err := next(ctx, request)
	if err != nil {
		return err
	}
	// Each protocol would make something else of it, and one of them an empty answer.
	if answer == nil || !answer.ProtoReflect().IsValid() || answer.ProtoReflect().Descriptor().FullName() != call.Method.output {
		slog.ErrorContext(ctx, "an extension gave neither an answer of the method nor an error", "part", "unisono/limits", "method", call.Path)
		return broke()
	}
	err = stream.Send(answer)
	if err != nil && ctx.Err() != nil {
		// The work is done. That nobody waits for it any more is found out here on some of the ways, and on others
		// never, and whoever writes down what has been done needs the same of all.
		followers.ended(nil)
	}
	return err
}

// follow lets the extensions begin to follow a call, each with what the one before has put into the context.
func (p *Program) follow(ctx context.Context, call *Call, followers *followers) context.Context {
	for _, extension := range p.extensions {
		followed, ended := extension.Follow(ctx, call)
		followers.add(ended)
		ctx = followed
	}
	return ctx
}

// enter shows the head of a call to the extensions, the first of them first. When one refuses it, those that
// have let it pass hear of it, the last of them first.
func (p *Program) enter(ctx context.Context, call *Call) (context.Context, error) {
	for inside, extension := range p.extensions {
		entered, err := extension.InterceptHead(ctx, call)
		if err != nil {
			for _, outside := range slices.Backward(p.extensions[:inside]) {
				_ = orBroke(ctx, call.Path, func() error { outside.Refused(ctx, call, err); return nil })
			}
			return ctx, err
		}
		ctx = entered
	}
	return ctx, nil
}

// held gives the method the message that has been read, and keeps its answer for the extensions.
type held struct {
	request, answer proto.Message
	taken           bool
}

func (h *held) Receive(message any) error {
	if h.taken {
		return io.EOF
	}
	h.taken = true
	to, isMessage := message.(proto.Message)
	if !isMessage {
		return connect.Errorf(connect.CodeInternal, "%T is no message of proto", message)
	}
	give(to, h.request)
	return nil
}

func (*held) SendHeaders() error { return nil }

func (h *held) Send(message any) error {
	answer, isMessage := message.(proto.Message)
	if !isMessage {
		return connect.Errorf(connect.CodeInternal, "%T is no message of proto", message)
	}
	h.answer = answer
	return nil
}

// give hands over what a message has, without taking a copy of what is in it.
func give(to, from proto.Message) {
	target, source := to.ProtoReflect(), from.ProtoReflect()
	source.Range(func(field protoreflect.FieldDescriptor, value protoreflect.Value) bool {
		target.Set(field, value)
		return true
	})
	target.SetUnknown(source.GetUnknown())
}
