package unisono

import (
	"context"
	"errors"
	"log/slog"
	"sync"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
)

// A stream is what a method gives its answers to when there may be many. Until the first of them begins it is a call like
// any other, and then it lasts for as long as somebody listens.
type stream struct {
	held

	of *passing
	// ctx is that of the method, and over ends it: with nil when whoever listens has gone, and else with the error that they
	// get.
	ctx  context.Context //nolint:containedctx // It lives as long as its method.
	over context.CancelCauseFunc
	// begun is closed when the method begins its answer, passed when the extensions have let that through, and ended when the
	// method has ended, as it said.
	begun, passed, ended chan struct{}
	said                 *connect.Error
	// begins closes begun, and nobody is why the answer could not begin.
	begins sync.Once
	nobody error
	// listens counts the loops over what a [Publisher] gives.
	listens atomic.Int64
	packed  []byte
	// slow breaks off one whose listener takes nothing any more.
	slow *time.Timer
}

type streamKey struct{}

// stream lets the method do its work. The extensions stand around the beginning of it: what one of them holds while the
// others work, such as a transaction, would else be held for days.
func (p *passing) stream(whole, ctx context.Context, request proto.Message, held *place) error {
	defer held.leave()
	inside, end := context.WithCancelCause(context.WithoutCancel(ctx))
	defer end(nil)
	defer context.AfterFunc(whole, func() { end(nil) })()
	// An extension may begin it once more, when the first time was in vain, or not at all.
	var to *stream
	_, said, isKnown := carryOut(ctx, inside, func() {}, p.call.Path, held.also(), nil, func() (proto.Message, *connect.Error) {
		return p.answered(inside, request, func(ctx context.Context, request proto.Message) (proto.Message, error) {
			to = &stream{
				of: p, over: end, said: broke(), begun: make(chan struct{}), passed: make(chan struct{}), ended: make(chan struct{}),
			}
			return to.begin(ctx, request)
		})
	})
	if !isKnown {
		p.goesOn = true
		if whyOver(whole) == nil {
			slog.ErrorContext(ctx, "a method has not begun its answers in the time of a call: one that has them not from All calls SendHeaders",
				"part", "unisono/stream", "method", p.call.Path)
			return connect.Errorf(connect.CodeDeadlineExceeded, "%s has not begun to answer in %s. It has to call SendHeaders.", p.call.Path, p.bounds.usually)
		}
		return said
	}
	if said != nil || to == nil {
		p.goesOn = to != nil && !to.hasEnded()
		return orNil(said)
	}
	p.coming.headersBack()
	if err := p.coming.SendHeaders(); err != nil {
		p.goesOn = true
		return err
	}
	close(to.passed)
	p.arrival.heardHere().begins()
	defer saysLate(inside, p.call.Path, to.ended)()
	<-to.ended
	if to.said != nil && !isOver(to.said.Code()) {
		return to.said
	}
	if why, is := errors.AsType[*connect.Error](context.Cause(inside)); is {
		return why
	}
	if whyOver(whole) != nil {
		return over(whole)
	}
	return orNil(to.said)
}

// orNil keeps an error that is none from being one: the nil of a type is not that of error.
func orNil(said *connect.Error) error {
	if said == nil {
		return nil
	}
	return said
}

// begin comes back when the method begins its answers, with an empty one, or when it has ended.
func (s *stream) begin(ctx context.Context, request proto.Message) (proto.Message, error) {
	s.request, s.ctx = request, context.WithValue(ctx, streamKey{}, s)
	go func() {
		defer close(s.ended)
		defer context.AfterFunc(s.of.ends.publishing, func() { s.hears(0) })()
		s.said = orBroke(s.ctx, s.of.call.Path, func() error { return s.of.work(s.ctx, s.of.spec, s) })
	}()
	select {
	case <-s.begun:
	case <-s.ended:
		if s.said != nil {
			return nil, s.said
		}
	}
	return s.of.call.Method.output.New().Interface(), nil
}

// hears counts the loops of the method. When the program stops all of them still get what was published. Then, or at once
// when there is none, the method ends with its context.
func (s *stream) hears(more int64) {
	if s.listens.Add(more) == 0 && s.of.ends.publishing.Err() != nil {
		s.over(errStops)
	}
}

func (s *stream) hasEnded() bool {
	select {
	case <-s.ended:
		return true
	default:
		return false
	}
}

// SendHeaders begins the answer, once, and waits until the extensions have let it through.
func (s *stream) SendHeaders() error {
	s.begins.Do(func() {
		close(s.begun)
		select {
		case <-s.passed:
		case <-s.ctx.Done():
			s.nobody = ended(s.ctx.Err())
		}
	})
	return s.nobody
}

// Send holds a message to what a protocol can carry, and not to the limits of the contract: that would take as long as all
// the rest.
func (s *stream) Send(message any) error {
	if err := s.SendHeaders(); err != nil {
		return err
	}
	answer, isMessage := message.(proto.Message)
	if !isMessage {
		return connect.Errorf(connect.CodeInternal, "%T is no message of proto", message)
	}
	if s.of.call.Protocol != "" {
		return s.goesOut(answer)
	}
	// In memory nobody packs it. It is done here all the same, and thrown away: a text that is not UTF-8 would else end the
	// stream only when the two live in two programs.
	packed, err := proto.MarshalOptions{}.MarshalAppend(s.packed[:0], answer)
	if err != nil {
		return connect.NewError(connect.CodeInternal, "An answer cannot be packed.").WithCause(err)
	}
	s.packed = packed
	heard := s.of.arrival.heardHere()
	if heard == nil {
		return s.of.coming.Send(answer)
	}
	if err := s.of.bounds.holds(packed, answer); err != nil {
		return err
	}
	// To hand it over here, and not through the stream of connect-go, is twice as fast.
	heard.gets(answer)
	return nil
}

// goesOut gives whoever listens as long to take a message as the answer of a call has.
func (s *stream) goesOut(answer proto.Message) error {
	if s.slow == nil {
		s.slow = time.AfterFunc(s.of.bounds.atMost, s.of.arrival.breaksOff)
	} else {
		s.slow.Reset(s.of.bounds.atMost)
	}
	defer s.slow.Stop()
	return s.of.coming.Send(answer)
}

// heardAtWork counts what waits for a subscriber of this program, and is nil for anybody else who listens.
func (s *stream) heardAtWork() *atomic.Int64 {
	if s.of.arrival.heardHere() == nil {
		return nil
	}
	return &s.of.places.atWork
}
