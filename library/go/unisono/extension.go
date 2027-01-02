package unisono

import (
	"context"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// An Extension carries options of a contract out, and stands around every call of the program. Each one has a
// [BaseExtension] in it, which does nothing in all steps, so it writes only those that it needs, and one more
// in a later version breaks nobody.
//
// The order is that of the list which the program is given, the same for all methods: the first extension
// stands outside of all others. A call through memory passes the same ones as one over the network. What an
// extension finds out it puts into the context, for the logic and for those further inside.
//
// Each step has to end when its context does, because Go stops no goroutine. Whoever calls waits for Follow and
// InterceptHead, whatever the time. What stands around the work is left behind, and keeps the place of the call.
type Extension interface {
	// Options are those that it carries out, as the code of the options has them: `authv1.E_Callers`.
	Options() []protoreflect.ExtensionType
	// Check looks at each method at the start, and can refuse it with what is wrong.
	Check(method *Method) error

	// Follow begins to follow a call that has come, before any InterceptHead. The function that it gives, or
	// nil, hears of the end of the call once, whatever becomes of it: refused, broken off before its work, or
	// broken by an extension. One that streams its answers ends with the last of them, which may be days later. The
	// first extension begins first and hears last. It is asked also for a message
	// to the address of MCP, as InterceptHead is: such a [Call] has no method, and what they put into the
	// context there does not come to the call of the tool, but for its place in the chain of calls.
	Follow(ctx context.Context, call *Call) (context.Context, func(End))
	// FollowOut begins to follow a call that goes out to a neighbour, before any Send.
	FollowOut(ctx context.Context, call *Outgoing) (context.Context, func(End))
	// FollowDelivery begins to follow what one subscriber does with a message that was published: [Program.Subscribe].
	// Nobody has called, so there is nothing to refuse, and the other steps hear nothing of it but of the calls that the
	// subscriber makes. The context has nothing of whoever has published: each message begins a chain of calls of its own.
	// An extension that breaks here keeps the message from nobody.
	FollowDelivery(ctx context.Context, delivery *Delivery) (context.Context, func(End))

	// InterceptHead sees a call before it is read, and may refuse it.
	InterceptHead(ctx context.Context, call *Call) (context.Context, error)
	// InterceptUnary stands around the work. The call has arrived and is read, and has its place. The answer that
	// next gives is the one of the logic, which may have kept it: nobody may change it, only give another one in its
	// place. The context of a change does not end when nobody waits any more: [HungUp].
	//
	// Of a method that streams it stands around the beginning. There next comes back, with an empty answer, when the method
	// begins its own, and the one that is given in its place means nothing. The method goes on with the context that next
	// got: what ends with this step, such as a transaction, is over in there.
	InterceptUnary(ctx context.Context, call *Call, request proto.Message, next Next) (proto.Message, error)
	// Refused hears that a call which this one has let pass goes no further: an extension further inside has
	// refused it in its InterceptHead, it has not arrived, it is too large or cannot be read, there was no place for
	// it, or its time was over before its work began. Such a call comes to no InterceptUnary. Nor does one whose
	// InterceptHead panics further inside, nor a message to the address of MCP, and what the server of MCP finds wrong
	// with that one by itself this step does not hear either: whoever has to hear of every end has it from Follow.
	Refused(ctx context.Context, call *Call, why error)

	// Send adds headers to a call that goes out to a neighbour. The context is that of whoever calls, so it
	// knows what the extensions and the logic have put there. With an error the call does not go out, and
	// whoever made it gets this error as one of the way to the neighbour.
	Send(ctx context.Context, header *connect.Header) error

	// VisibleInMCP gives of these methods those that whoever asks gets to see as tools and events of MCP. It is
	// asked when an agent wants a list of them, or what the program is about: once, for the whole list, with what
	// the extensions have put into the context at the address of MCP. The next one gets what this one has left,
	// so a method is shown that none of them leaves out.
	//
	// It protects nothing: whoever knows the name of a tool can call it, and is refused by InterceptHead as
	// ever. With an error whoever asks gets this error, and no list. It says nothing of where to sign in: whoever
	// has to do that is told so by InterceptHead at the address of MCP.
	VisibleInMCP(ctx context.Context, methods []*Method) ([]*Method, error)

	extension()
}

// Next is what stands further inside of an extension: the other ones, and then the logic.
type Next func(ctx context.Context, request proto.Message) (proto.Message, error)

// A Call is one that has come: of a method, or a message to the address of MCP.
type Call struct {
	// Method is the one that is called, and nil at the address of MCP.
	Method *Method
	// Open are the methods that are open there, at the address of MCP.
	Open []*Method
	// Path is that of the method, `/library.books.v1.BooksService/GetBook`, or the address of MCP.
	Path string
	// Verb is that of HTTP, at the address of MCP.
	Verb string
	// Protocol is the one by which it came, as connect-go names it, such as `grpc`, or `mcp`, and "" when it
	// came through memory.
	Protocol string
	// Header came with it. Nobody may change it.
	Header *connect.Header
	// ResponseHeader goes back, with an answer as with an error. MCP has no headers for a tool: what is put here
	// for a method goes back over MCP only with `unauthenticated`, and at the address of MCP, where Method is nil,
	// always. When connect-go has refused a call by itself, its answer is written before anybody is asked.
	ResponseHeader *connect.Header
}

// Outgoing is a call that goes out to a neighbour, before it is sent.
type Outgoing struct {
	// Path is that of the method, `/library.books.v1.BooksService/GetBook`.
	Path string
	// Address is where the program of the neighbour is, and "" when it is this one.
	Address string
	// Header goes along with it.
	Header *connect.Header

	handed []handed
}

type handed struct{ key, value any }

type handedKey struct{}

// HandOver gives the extension itself this value at a neighbour in this program: it stands there in the context, under the
// same key, from the first step on. To a neighbour in another program nothing goes, and what comes from outside never has
// it. So it is for what the extension finds out there in another way, such as by asking once more: to the component the
// result has to be the same. With a key of a type that only the extension knows, no logic sees the value. Two programs
// in one process share their memory: what holds for one of them alone has to say for which.
//
// It is for [Extension.FollowOut], and does nothing after it.
func (o *Outgoing) HandOver(key, value any) {
	if o.Address == "" {
		o.handed = append(o.handed, handed{key, value})
	}
}

// A Delivery is one message of a stream, for one who has subscribed to it.
type Delivery struct {
	// Data is the name of the message, `library.books.v1.WatchReturnsResponse`.
	Data string
	// Subscriber is the name of the function that gets it, as the code has it.
	Subscriber string
}

// End is how a call has ended, or the work of a subscriber. That of a change is told when its work has ended, which may be
// long after whoever called has gone.
type End struct {
	// Err is nil for an answer. It is a type of its own, so look at it itself: put into a variable of type error,
	// the nil of an answer is an error like any other.
	Err *connect.Error
	// Stopped tells that nobody has heard of the error: whoever called has hung up, `canceled`, or waited no
	// longer, `deadline_exceeded`.
	Stopped bool
}

// Code is `ok` for an answer, and else that of the error as connect-go writes it, such as `not_found`.
func (e End) Code() string {
	if e.Err == nil {
		return "ok"
	}
	return e.Err.Code().String()
}

// BaseExtension does nothing in every step of an [Extension].
type BaseExtension struct{}

// Options names none.
func (BaseExtension) Options() []protoreflect.ExtensionType { return nil }

// Check lets every method pass.
func (BaseExtension) Check(*Method) error { return nil }

// Follow follows nothing.
func (BaseExtension) Follow(ctx context.Context, _ *Call) (context.Context, func(End)) {
	return ctx, nil
}

// FollowOut follows nothing.
func (BaseExtension) FollowOut(ctx context.Context, _ *Outgoing) (context.Context, func(End)) {
	return ctx, nil
}

// FollowDelivery follows nothing.
func (BaseExtension) FollowDelivery(ctx context.Context, _ *Delivery) (context.Context, func(End)) {
	return ctx, nil
}

// InterceptHead lets every call pass.
func (BaseExtension) InterceptHead(ctx context.Context, _ *Call) (context.Context, error) {
	return ctx, nil
}

// InterceptUnary lets the others do their work.
func (BaseExtension) InterceptUnary(ctx context.Context, _ *Call, request proto.Message, next Next) (proto.Message, error) {
	return next(ctx, request)
}

// Refused does not mind.
func (BaseExtension) Refused(context.Context, *Call, error) {}

// Send adds nothing.
func (BaseExtension) Send(context.Context, *connect.Header) error { return nil }

// VisibleInMCP leaves nothing out.
func (BaseExtension) VisibleInMCP(_ context.Context, methods []*Method) ([]*Method, error) {
	return methods, nil
}

func (BaseExtension) extension() {}
