package unisono

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"os"
	"slices"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

// answer lets a component answer a call, with all that stands around its methods, whichever way the call comes. What is
// known of the call is a copy: the work may go on when connect-go has done with it.
func (c *Component) answer(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
	info, _ := connect.CallInfoForServerContext(ctx)
	return c.call(ctx, info, spec.Procedure, stream)
}

func (c *Component) call(ctx context.Context, info *connect.CallInfo, path string, stream connect.ServerStream) error {
	own := &connect.CallInfo{
		Spec: info.Spec, PeerAddr: info.PeerAddr, Protocol: info.Protocol, Codec: info.Codec,
		RequestEncoding: info.RequestEncoding, ResponseEncoding: info.ResponseEncoding, TransportInfo: info.TransportInfo,
	}
	for name, values := range info.RequestHeader().All() {
		own.RequestHeader().SetValues(name, values)
	}
	return c.services.Call(ctx, path, own, &coming{stream, own, info})
}

// coming is a call that has come, and what is known of it: here, and in connect-go.
type coming struct {
	connect.ServerStream

	own, given *connect.CallInfo
}

// headersBack lets connect-go have those that go back.
func (c *coming) headersBack() {
	for _, one := range []struct{ to, from *connect.Header }{
		{c.given.ResponseHeader(), c.own.ResponseHeader()}, {c.given.ResponseTrailer(), c.own.ResponseTrailer()},
	} {
		for name := range one.to.All() {
			one.to.Delete(name)
		}
		for name, values := range one.from.All() {
			one.to.SetValues(name, values)
		}
	}
}

// around lets the extensions stand around a method. connect-go reads a call only in the code of the method, inside of
// all interceptors. An extension that opens a transaction would open it there for a call that has not arrived. So the
// call is read here, before the work begins.
func (p *Program) around(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		come, _ := stream.(*coming)
		passing := &passing{
			Program: p, spec: spec, coming: come, arrival: arrivalOf(ctx), followers: newFollowers(ctx, spec.Procedure),
			call: &Call{
				Method: p.methods[spec.Procedure], Path: spec.Procedure, Protocol: come.own.Protocol,
				Header: come.own.RequestHeader(), ResponseHeader: come.own.ResponseHeader(),
			},
			work: next,
		}
		passing.arrival.hasCome()
		said := orBroke(ctx, spec.Procedure, func() error { return goesOut(ctx, spec.Procedure, passing.pass(ctx)) })
		if !passing.goesOn {
			come.headersBack()
		}
		if !passing.isChange || !passing.goesOn {
			passing.followers.ended(said)
		}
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
			logPanic(ctx, "method", path)
			said = broke()
		}
	}()
	return named(do())
}

func broke() *connect.Error { return connect.NewError(connect.CodeInternal, "The call broke.") }

// passing is a call on its way through the extensions to the method and back.
type passing struct {
	*Program

	spec      connect.Spec
	coming    *coming
	arrival   *arrival
	call      *Call
	followers *followers
	work      connect.ServerFunc
	// isChange tells that the work of a change has begun. When the caller has gone, only the work knows how it ends.
	isChange bool
	// goesOn tells that the caller has gone and the work has not ended, so what it has is its own.
	goesOn bool
}

func (p *passing) pass(whole context.Context) error {
	ctx, places := whole, p.places
	streams := p.call.Method.streams
	if streams {
		var end context.CancelFunc
		ctx, end = context.WithTimeout(whole, p.bounds.usually)
		defer end()
		places = p.streams
	}
	ctx = p.follow(ctx, p.call, p.followers)
	ctx, err := p.enter(ctx, p.call)
	if err != nil {
		return err
	}
	request := p.call.Method.input.New().Interface()
	if err := p.receive(ctx, request); err != nil {
		p.refused(ctx, p.extensions, p.call, err)
		return err
	}
	held, err := p.begin(ctx, places)
	if err != nil {
		p.refused(ctx, p.extensions, p.call, err)
		return err
	}
	p.coming.headersBack()
	ctx = context.WithValue(ctx, placeKey{}, held)
	if streams {
		return p.stream(whole, ctx, request, held)
	}
	inside, end := ctx, func() {}
	var told func(*connect.Error)
	if p.isChange = p.spec.IdempotencyLevel != connect.IdempotencyNoSideEffects; p.isChange {
		inside, end = p.timeOfAChange(ctx)
		told = p.followers.toldByTheWork
	}
	answer, said, hasEnded := carryOut(ctx, inside, end, p.call.Path, held, told, func() (proto.Message, *connect.Error) {
		return p.answered(inside, request, p.once)
	})
	if p.goesOn = !hasEnded; p.goesOn || said != nil {
		return said
	}
	p.coming.headersBack()
	err = p.coming.Send(answer)
	if err != nil && (whyOver(ctx) != nil || isOver(named(err).Code())) {
		// The work is done. That nobody waits for it any more is found out here on some of the ways, through memory a
		// moment before the context says so, and on others never. Whoever writes down what has been done needs the same
		// of all.
		p.followers.ended(nil)
	}
	return err
}

// receive reads the call, which has to arrive in its time.
func (p *passing) receive(ctx context.Context, request proto.Message) error {
	err := p.coming.Receive(request)
	if err != nil {
		if errors.Is(err, os.ErrDeadlineExceeded) {
			return tooSlow(ctx)
		}
		return sized(err)
	}
	p.coming.own.ReceiveStats = p.coming.given.ReceiveStats
	if p.call.Protocol == "" || p.call.Protocol == connectmcp.Protocol {
		// Over the others it has been looked at before it was read.
		return p.bounds.hold(request)
	}
	return nil
}

// begin gives the call its place, unless it comes from inside of the program. Until then nothing has been done.
func (p *passing) begin(ctx context.Context, places *places) (*place, error) {
	held, err := p.arrival.place(ctx, places)
	if err == nil && whyOver(ctx) != nil {
		held.leave()
		return nil, tooLate(ctx)
	}
	return held, err
}

// once lets the method do its work and gives its answer.
func (p *passing) once(ctx context.Context, request proto.Message) (proto.Message, error) {
	held := &held{request: request}
	if err := p.work(ctx, p.spec, held); err != nil {
		return nil, err
	}
	return held.answer, nil
}

// answered does the work: the extensions, and the method inside of them.
func (p *passing) answered(ctx context.Context, request proto.Message, next Next) (answer proto.Message, said *connect.Error) {
	said = orBroke(ctx, p.call.Path, func() (err error) {
		for _, extension := range slices.Backward(p.extensions) {
			inside := next
			next = func(ctx context.Context, request proto.Message) (proto.Message, error) {
				return extension.InterceptUnary(ctx, p.call, request, inside)
			}
		}
		answer, err = next(ctx, request)
		if err != nil {
			return goesOut(ctx, p.call.Path, err)
		}
		// Each protocol would make something else of it, and one of them an empty answer.
		if answer == nil || !answer.ProtoReflect().IsValid() || answer.ProtoReflect().Descriptor().FullName() != p.call.Method.output.Descriptor().FullName() {
			slog.ErrorContext(ctx, "an extension gave neither an answer of the method nor an error", "part", "unisono/limits", "method", p.call.Path)
			return broke()
		}
		return nil
	})
	return answer, said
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
			p.refused(ctx, p.extensions[:inside], call, err)
			return ctx, err
		}
		ctx = entered
	}
	return ctx, nil
}

// refused tells those that have let a call pass that it goes no further, the last of them first.
func (p *Program) refused(ctx context.Context, passed []Extension, call *Call, why error) {
	for _, outside := range slices.Backward(passed) {
		_ = orBroke(ctx, call.Path, func() error { outside.Refused(ctx, call, why); return nil })
	}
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
