package unisono

import (
	"context"
	"crypto/tls"
	"errors"
	"io"
	"maps"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

// out lets the extensions follow a call that goes out to a neighbour, and add to it. The address is that of the program
// of the neighbour, and "" when it is this one. holds looks at the answer, when nothing has done so before it was read.
func (p *Program) out(address string, holds func(proto.Message) error) connect.ClientInterceptor {
	var at string
	there, err := url.Parse(address)
	if err == nil {
		at = there.Host
	}
	return func(next connect.ClientFunc) connect.ClientFunc {
		return func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
			next, end := next, func() {}
			if one, _ := ctx.Value(hearsKey{}).(*hearing); one != nil {
				one.isOurs = true
				if at != "" && one.ip == "" {
					return one.asksWhere(ctx, spec, there.Hostname(), next)
				}
				// It is for the way to the neighbour. An extension may make calls of its own before.
				ctx = context.WithValue(ctx, hearsKey{}, (*hearing)(nil))
				way := next
				next = func(ctx context.Context, spec connect.Spec) (connect.ClientStream, error) {
					return way(context.WithValue(ctx, hearsKey{}, one), spec)
				}
			}
			streams := spec.StreamType == connect.StreamTypeServer
			if _, limited := ctx.Deadline(); !limited && !streams {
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
			return &sent{stream, followers, restore, end, holds, at, streams}, nil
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
	if len(call.handed) > 0 {
		ctx = context.WithValue(ctx, handedKey{}, call.handed)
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
	// Where the program of the neighbour is, and "" when it is this one.
	at string
	// streams is so when many answers may come.
	streams bool
}

// brokenWay is why a neighbour in another program could not be asked, such as that nobody listens there, or that its
// certificate is not good.
type brokenWay struct{ at, why string }

func (b *brokenWay) Error() string { return b.why }

// noWay is why there is no connection, in words of this package. At which address, its [brokenWay] says.
type noWay string

func (n noWay) Error() string { return string(n) }

// withWhy keeps for the log what has happened on the way. An error that the neighbour has answered has no cause, and one
// of a neighbour in this program has that of its logic, which is not for the log of whoever calls.
func (s *sent) withWhy(err error) error {
	said := problem.Find(err)
	if s.at == "" || said.Code() != connect.CodeUnavailable || said.Unwrap() == nil {
		return err
	}
	return said.WithCause(&brokenWay{s.at, whyBroken(said.Unwrap())})
}

// whyBroken has no words of the neighbour but the names in its certificate. Go repeats what it cannot read, and it may
// be somebody else who answers there, and say what is not for the log.
func whyBroken(err error) string {
	if whole, is := errors.AsType[*url.Error](err); is {
		err = whole.Err
	}
	if no, is := errors.AsType[noWay](err); is {
		return string(no)
	}
	_, ofTheNetwork := errors.AsType[net.Error](err)
	_, ofTheCertificate := errors.AsType[*tls.CertificateVerificationError](err)
	if ofTheNetwork || ofTheCertificate || errors.Is(err, http.ErrSchemeMismatch) || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
		return err.Error()
	}
	return "the connection broke, or what came is no answer of HTTP"
}

// Send refuses what no protocol would carry. Else a test with a neighbour in memory would pass, and the same call break as
// soon as the neighbour lives elsewhere. What a neighbour answers is looked at before it leaves the method.
func (s *sent) Send(message any) error {
	if asked, isMessage := message.(proto.Message); isMessage && s.at == "" {
		if place := notText(asked.ProtoReflect()); place != nil {
			return s.unlessBroken(connect.Errorf(connect.CodeInternal, "%s is not written in UTF-8.", strings.Join(place, ".")))
		}
	}
	return s.unlessBroken(s.ClientStream.Send(message))
}

func (s *sent) CloseSend() error { return s.unlessBroken(s.ClientStream.CloseSend()) }

// unlessBroken lets those who follow hear of an error, but of io.EOF: it says that the neighbour has ended the
// call already, and Receive says how.
func (s *sent) unlessBroken(err error) error {
	if err != nil && !errors.Is(err, io.EOF) {
		err = s.withWhy(err)
		s.followers.ended(named(err))
	}
	return err
}

func (s *sent) Receive(message any) error {
	err := s.ClientStream.Receive(message)
	if s.streams && errors.Is(err, io.EOF) {
		// So a stream says that it has ended well.
		s.followers.ended(nil)
		return err
	}
	if answer, isMessage := message.(proto.Message); err == nil && isMessage && s.holds != nil {
		err = s.holds(answer)
	}
	if err = sized(err); err == errTooLarge { //nolint:errorlint // It is this one, or none.
		err = errTooLarge.WithRemote()
	}
	if err != nil {
		err = s.withWhy(err)
	}
	if err != nil || !s.streams {
		s.followers.ended(named(err))
	}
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
