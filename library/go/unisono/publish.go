package unisono

import (
	"context"
	"fmt"
	"iter"
	"sync"
	"sync/atomic"

	"connectrpc.com/connect/v2"
)

// ahead is how many messages may wait for one who listens. They are counted and not weighed.
const ahead = 10_000

// A Publisher gives data to everybody who listens to a method of the component, in this program and in others. The program
// makes it with [Program.Publisher], and the component gets it when it is made. The zero Publisher reaches nobody: take it
// for a test of the component alone.
type Publisher[Data any] struct{ to *publication[Data] }

// Publisher gives what a component of this program publishes such data with:
//
//	shelf := books.NewShelf(program.Publisher[*booksv1.ReturnedBook]())
func (p *Program) Publisher[Data any]() Publisher[Data] {
	return Publisher[Data]{&publication[Data]{program: p, listeners: map[*listener[Data]]struct{}{}}}
}

// Publish gives data to all who listen now, and waits for none of them. All get the same and nobody a copy, so nobody
// changes it afterwards, whoever has published it neither:
//
//	if err := tx.Commit(ctx); err != nil {
//		return nil, err
//	}
//	s.returned.Publish(returned)
//
// What one goroutine publishes comes in its order. For each who listens 10 000 messages may wait, however large they are.
// Whoever is slower than that gets those that wait, and then the end of their stream with an error, `resource_exhausted`.
//
// Nothing is kept: what nobody listens to is gone. What must not be lost belongs into a database of the application.
func (p Publisher[Data]) Publish(data Data) {
	if p.to == nil {
		return
	}
	p.to.mu.Lock()
	defer p.to.mu.Unlock()
	for one := range p.to.listeners {
		one.counts(1)
		select {
		case one.waiting <- data:
		default:
			one.counts(-1)
			one.isTooSlow = true
			p.to.ends(one)
		}
	}
}

var (
	errTooSlow = connect.NewError(connect.CodeResourceExhausted,
		fmt.Sprintf("More than %d messages wait to be read, so the stream ends here. Ask again.", ahead))
	errStops = connect.NewError(connect.CodeUnavailable, "The program stops. Ask again.")
)

// All gives whatever is published from now on. It is the loop of a method that streams:
//
//	func (s *Shelf) WatchReturns(ctx context.Context, asked *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
//		for returned := range s.returned.All(ctx) {
//			if err := to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build()); err != nil {
//				return err
//			}
//		}
//		return nil
//	}
//
// It belongs to all who listen, so nobody changes it. It listens from this call on, and its loop begins the answer: so whoever
// has called knows then that they miss nothing. What they have to know first, such as how things stand, the method sends
// between All and the loop.
//
// The loop ends with ctx. It ends too when the program stops, or when whoever listens is too slow for what is published:
// then the stream ends with an error whatever the method gives, so that it is asked for again, and so does its ctx. While it
// lasts, nothing is missing in it, but what the method still has in hand then is lost: it sends one before it takes the next.
func (p Publisher[Data]) All(ctx context.Context) iter.Seq[Data] {
	if p.to == nil {
		return func(func(Data) bool) {}
	}
	own := &listener[Data]{waiting: make(chan Data, ahead)}
	stream, _ := ctx.Value(streamKey{}).(*stream)
	if stream != nil {
		stream.hears(1)
		own.atWork = stream.heardAtWork()
	}
	p.to.begins(own)
	atTheStop := context.AfterFunc(p.to.program.ends.publishing, func() { p.to.end(own) })
	// Also when nobody goes through it, nothing waits there for ever.
	leaves := sync.OnceFunc(func() {
		atTheStop()
		p.to.end(own)
		for range own.waiting {
			own.counts(-1)
		}
		if stream != nil {
			stream.hears(-1)
		}
	})
	context.AfterFunc(ctx, leaves)
	return func(yield func(Data) bool) {
		defer leaves()
		if stream != nil {
			// It fails only when nobody listens any more, and then ctx has ended.
			_ = stream.SendHeaders()
		}
		for data := range own.waiting {
			if !own.does(data, yield) {
				return
			}
		}
		if stream != nil && own.isTooSlow {
			stream.over(errTooSlow)
		}
	}
}

// A publication is what one [Publisher] publishes, and who listens to it.
type publication[Data any] struct {
	program   *Program
	mu        sync.Mutex
	listeners map[*listener[Data]]struct{}
}

// A listener is one loop over what is published.
type listener[Data any] struct {
	waiting chan Data
	// isTooSlow tells why it has ended. It is there when waiting is closed.
	isTooSlow bool
	// atWork counts what waits for a subscriber of this program, which does all of it before the program ends. For all
	// others it is nil.
	atWork *atomic.Int64
}

func (l *listener[Data]) counts(more int64) {
	if l.atWork != nil {
		l.atWork.Add(more)
	}
}

// does lets the loop have one. It is done when the loop asks for the next one, or breaks.
func (l *listener[Data]) does(data Data, yield func(Data) bool) bool {
	defer l.counts(-1)
	return yield(data)
}

func (p *publication[Data]) begins(one *listener[Data]) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.listeners[one] = struct{}{}
}

func (p *publication[Data]) end(one *listener[Data]) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.ends(one)
}

// ends gives a listener no more, once. What waits for it, it still gets. Whoever asks holds mu.
func (p *publication[Data]) ends(one *listener[Data]) {
	if _, listens := p.listeners[one]; !listens {
		return
	}
	delete(p.listeners, one)
	close(one.waiting)
}
