package unisono

import (
	"context"
	"errors"
	"io"
	"maps"
	"sync"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

// out lets the extensions follow a call that goes out to a neighbour, and add to it. The address is that of the program
// of the neighbour, and "" when it is this one. holds looks at the answer, when nothing has done so before it was read.
func (p *Program) out(address string, holds func(proto.Message) error) connect.ClientInterceptor {
	return func(next connect.ClientFunc) connect.ClientFunc {
		return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
			end := func() {}
			if _, limited := ctx.Deadline(); !limited {
				// It comes from outside of any call, and nothing else would end it when the neighbour falls silent.
				ctx, end = context.WithTimeout(ctx, p.bounds.atMost)
			}
			info, _ := connect.CallInfoForClientContext(ctx)
			call := &Outgoing{Path: spec.Procedure, Address: address, Header: info.RequestHeader()}
			followers, restore := newFollowers(ctx, spec.Procedure), ownHeaders(call.Header)
			var stream connect.ClientStream
			said := orBroke(ctx, spec.Procedure, func() (err error) {
				stream, err = p.send(ctx, call, spec, followers, next)
				return err
			})
			if said != nil {
				// To whoever made the call it is one of the way to the neighbour.
				said = said.WithRemote()
				followers.ended(said)
				restore()
				end()
				return nil, said
			}
			return &sent{stream, followers, restore, end, holds}, nil
		}
	}
}

func (p *Program) send(
	ctx context.Context, call *Outgoing, spec connect.Spec, followers *followers, next connect.ClientFunc,
) (connect.ClientStream, error) {
	for _, extension := range p.extensions {
		followed, ended := extension.FollowOut(ctx, call)
		followers.add(ended)
		ctx = followed
	}
	for _, extension := range p.extensions {
		if err := extension.Send(ctx, call.Header); err != nil {
			if isOwn := whyOver(ctx) == nil || !isEnd(err, nil); isOwn && problem.Find(err) == nil {
				logPlain(ctx, call.Path, err)
			}
			return nil, err
		}
	}
	return next(ctx, spec)
}

// ownHeaders gives what takes everything out again that the extensions add. The logic may make its next call with
// the same headers, and that one would go out with a token of this one.
func ownHeaders(header *connect.Header) (restore func()) {
	own := maps.Collect(header.All())
	return sync.OnceFunc(func() {
		for name := range header.All() {
			header.Delete(name)
		}
		for name, values := range own {
			header.SetValues(name, values)
		}
	})
}

// sent is a call that is on its way. Those who follow it hear of its end when its answer is there.
type sent struct {
	connect.ClientStream

	followers *followers
	restore   func()
	end       context.CancelFunc
	holds     func(proto.Message) error
}

func (s *sent) Send(message any) error {
	return s.unlessBroken(s.ClientStream.Send(message))
}

func (s *sent) CloseSend() error { return s.unlessBroken(s.ClientStream.CloseSend()) }

// unlessBroken lets those who follow hear of an error, but of io.EOF: it says that the neighbour has ended the
// call already, and Receive says how.
func (s *sent) unlessBroken(err error) error {
	if err != nil && !errors.Is(err, io.EOF) {
		s.followers.ended(named(err))
	}
	return err
}

func (s *sent) Receive(message any) error {
	err := s.ClientStream.Receive(message)
	if answer, isMessage := message.(proto.Message); err == nil && isMessage && s.holds != nil {
		err = s.holds(answer)
	}
	if err = sized(err); err == errTooLarge { //nolint:errorlint // It is this one, or none.
		err = errTooLarge.WithRemote()
	}
	s.followers.ended(named(err))
	return err
}

// Close comes always, and also when nobody could ask for the answer.
func (s *sent) Close() error {
	err := s.ClientStream.Close()
	s.followers.ended(ended(context.Canceled))
	s.restore()
	s.end()
	return err
}
