package unisono

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"maps"
	"math/rand/v2"
	"net"
	"net/http"
	"reflect"
	"runtime"
	"slices"
	"strings"
	"sync/atomic"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

const (
	// again is how long a subscription waits on the average before it asks again, and lookEvery how often it looks for new
	// copies of the neighbour.
	again, lookEvery = time.Second, 5 * time.Second
	// goesWell is how long a stream has to last until the log takes it for one that is heard again.
	goesWell = 10 * time.Second
)

// Subscribe asks a neighbour what one of its methods streams, and lets receive get each message, for as long as the program
// runs. Whether the neighbour lives in this program or in another one, only the way to it says:
//
//	toBooks := booksv1.NewBooksServiceClient(program.Nearby(books)) // or the client that At gives
//	err := program.Subscribe(ctx, toBooks.WatchReturns, &booksv1.WatchReturnsRequest{}, letters.Returned)
//
// A client that no program has made is refused. receive gets one message after the other, in nobody's name, and has for each
// as long as a call may take. An error or a panic is a line in the log, and then the next one comes.
//
// To a neighbour in this program Subscribe comes back when it listens, or with the error when the method refuses. It does not
// wait for one in another program. Every address that the name of that one has is heard, each over a connection of its own,
// and looked for every 5 seconds: give a name whose addresses are the copies themselves, such as that of a headless service
// of Kubernetes. Behind one address for all of them it hears one.
//
// A stream that ends with an error is asked for again after about a second, and what was published meanwhile is missing. One
// that the method ends by itself is over. ctx goes along with the question, as the token of the program in it does. Its end
// ends nothing: [Program.Serve] and [Program.Finish] do, when all that was published in this program is done.
func (p *Program) Subscribe[Question, Data proto.Message, Answers interface {
	Receive() (Data, error)
	Close() error
}](ctx context.Context, asks func(context.Context, Question) (Answers, error), question Question, receive func(context.Context, Data) error) error {
	var none Data
	// Two copies may be asked at the same moment, and connect-go writes into what the context has for a call.
	var headers map[string][]string
	if info, has := connect.CallInfoForClientContext(ctx); has {
		headers = maps.Collect(info.RequestHeader().All())
	}
	its := &subscription{program: p, delivery: Delivery{Data: string(none.ProtoReflect().Descriptor().FullName()), Subscriber: nameOf(receive)}}
	its.asks = func(ctx context.Context, one *hearing) error {
		one.gets = func(message proto.Message) {
			// All others who listen have the same one, and this one may change its own.
			data, _ := none.ProtoReflect().New().Interface().(Data)
			proto.Merge(data, message)
			its.does(p.ends.publishing, func(ctx context.Context) error { return receive(ctx, data) })
		}
		ctx, info := connect.NewClientContext(context.WithValue(ctx, hearsKey{}, one))
		for name, values := range headers {
			info.RequestHeader().SetValues(name, values)
		}
		answers, err := asks(ctx, question)
		if !one.isOurs {
			if err == nil {
				_ = answers.Close()
			}
			return errStranger
		}
		if err != nil {
			return err
		}
		defer func() { _ = answers.Close() }()
		for {
			data, err := answers.Receive()
			if err != nil {
				return err
			}
			its.does(p.ends.hearing, func(ctx context.Context) error { return receive(ctx, data) })
		}
	}
	lasting, end := context.WithCancel(context.WithoutCancel(ctx))
	context.AfterFunc(p.ends.publishing, end)
	said := make(chan error, 1)
	go its.hears(lasting, &hearing{said: said})
	return <-said
}

// A subscription is one of this program to one method.
type subscription struct {
	program  *Program
	delivery Delivery
	// asks the neighbour, and comes back with the end of its stream.
	asks func(context.Context, *hearing) error
}

// A hearing is what a subscription has of its neighbour: of the one in this program, or of one copy of it at an address.
type hearing struct {
	// ip is the address, and "" in this program.
	ip string
	// isOurs is so when the way to the neighbour is one that a program has made.
	isOurs bool
	// where is the name of a neighbour in another program, which only the way to it knows.
	where string
	// toBegin is how long the copy may take to begin its answer.
	toBegin time.Duration
	// gets hands a message over in this program, past the stream of connect-go.
	gets func(proto.Message)
	// said hears once that the stream has begun, or why not.
	said chan error
	// isHeard is so while the stream lasts.
	isHeard atomic.Bool
	// end ends it.
	end context.CancelFunc
}

type hearsKey struct{}

// begins is told when the neighbour has begun its answer.
func (h *hearing) begins() {
	if h != nil {
		h.isHeard.Store(true)
		h.says(nil)
	}
}

func (h *hearing) says(why error) {
	select {
	case h.said <- why:
	default:
	}
}

var (
	errElsewhere = errors.New("the neighbour lives in another program")
	errStranger  = connect.NewError(connect.CodeFailedPrecondition, "Whoever subscribes needs a client that Nearby or At of a program has given.")
)

// asksWhere finds out the name of a neighbour in another program, and whether it can stream there: over MCP it cannot.
func (h *hearing) asksWhere(ctx context.Context, spec connect.Spec, name string, next connect.ClientFunc) (connect.ClientStream, error) {
	way, err := next(ctx, spec)
	if err != nil {
		return nil, err
	}
	// Nothing has gone out.
	_ = way.Close()
	h.where = name
	return nil, errElsewhere
}

// hears asks the neighbour again and again, until ctx ends or the method ends its stream by itself.
func (s *subscription) hears(ctx context.Context, one *hearing) {
	known := ""
	for isFirst := true; ; isFirst = false {
		asked := time.Now()
		isBack := time.AfterFunc(goesWell, func() {
			if one.isHeard.Load() && !isFirst {
				s.line(ctx, slog.LevelInfo, "the neighbour is heard again", "address", one.ip)
			}
		})
		why := s.asks(ctx, one)
		isBack.Stop()
		wasHeard := one.isHeard.Swap(false)
		switch {
		case one.where != "" && one.ip == "":
			one.says(nil)
			s.looks(ctx, one.where)
			return
		case isFirst && !wasHeard && one.ip == "" && !errors.Is(why, io.EOF) && connect.CodeOf(why) != connect.CodeUnavailable:
			// What may pass is tried again, as it is when the neighbour lives elsewhere.
			one.says(why)
			return
		}
		one.says(nil)
		if errors.Is(why, io.EOF) || ctx.Err() != nil || s.program.ends.publishing.Err() != nil {
			return
		}
		said := saidOf(why)
		if words := fmt.Sprint(said...); words != known || time.Since(asked) > goesWell {
			known = words
			s.line(ctx, slog.LevelWarn, "a neighbour is not heard, and is asked again", append(said, "address", one.ip)...)
		}
		// Not all of them at the same moment, when a neighbour comes back.
		if sleeps(ctx, again/2+rand.N(again)) { //nolint:gosec // It is no secret.
			return
		}
	}
}

// sleeps tells whether ctx has ended meanwhile.
func sleeps(ctx context.Context, most time.Duration) (isOver bool) {
	select {
	case <-ctx.Done():
		return true
	case <-time.After(most):
		return false
	}
}

// looks hears each copy of a neighbour that its name gives the address of.
func (s *subscription) looks(ctx context.Context, name string) {
	ctx, end := context.WithCancel(ctx)
	defer context.AfterFunc(s.program.ends.hearing, end)()
	defer end()
	copies, known := map[string]*hearing{}, ""
	for {
		found, err := addressesOf(ctx, name)
		if err != nil && err.Error() != known && ctx.Err() == nil {
			s.line(ctx, slog.LevelWarn, "a neighbour is not found, and is looked for again", "name", name, "why", err.Error())
		}
		known = fmt.Sprint(err)
		for _, ip := range found {
			if copies[ip] == nil {
				own, end := context.WithCancel(ctx)
				copies[ip] = &hearing{ip: ip, end: end, toBegin: s.program.bounds.atMost}
				s.line(ctx, slog.LevelInfo, "a neighbour is asked", "name", name, "address", ip)
				go s.hears(own, copies[ip])
			}
		}
		for ip, one := range copies {
			// One that is heard may still have something to say when its name is gone.
			if !slices.Contains(found, ip) && !one.isHeard.Load() {
				one.end()
				delete(copies, ip)
			}
		}
		if sleeps(ctx, lookEvery) {
			return
		}
	}
}

// addressesOf gives the addresses of one kind, those of IPv4 when there are any: a copy that has one of each would be heard
// twice.
func addressesOf(ctx context.Context, name string) ([]string, error) {
	found, err := net.DefaultResolver.LookupHost(ctx, name)
	isOld := func(one string) bool { return net.ParseIP(one).To4() != nil }
	if slices.ContainsFunc(found, isOld) {
		found = slices.DeleteFunc(found, func(one string) bool { return !isOld(one) })
	}
	return found, err
}

// eachCopy sends the question of a subscription to the copy of the neighbour that it is for, over a connection of its own.
type eachCopy struct{ *http.Transport }

func (e eachCopy) RoundTrip(request *http.Request) (*http.Response, error) {
	one, _ := request.Context().Value(hearsKey{}).(*hearing)
	if one == nil {
		return e.Transport.RoundTrip(request)
	}
	own := e.Clone()
	own.DisableKeepAlives = true
	own.ResponseHeaderTimeout = one.toBegin
	own.DialContext = func(ctx context.Context, network, address string) (net.Conn, error) {
		_, port, err := net.SplitHostPort(address)
		if err != nil {
			return nil, err
		}
		return reach(ctx, network, net.JoinHostPort(one.ip, port))
	}
	answer, err := own.RoundTrip(request)
	if err == nil {
		one.begins()
	}
	return answer, err
}

// does one, in nobody's name, unless it has come after this has ended: then the program waits for what was there before.
func (s *subscription) does(until context.Context, work func(context.Context) error) {
	s.program.places.atWork.Add(1)
	defer s.program.places.atWork.Add(-1)
	if until.Err() != nil {
		return
	}
	ctx, end := context.WithTimeout(context.Background(), s.program.bounds.atMost)
	defer end()
	var followers []func(End)
	for _, extension := range s.program.extensions {
		// Nobody tries it again, so one that breaks keeps nothing from the subscriber.
		_ = s.orBroke(ctx, func() error {
			its := s.delivery
			followed, ended := extension.FollowDelivery(ctx, &its)
			if ended != nil {
				followers = append(followers, ended)
			}
			ctx = followed
			return nil
		})
	}
	late := time.AfterFunc(s.program.bounds.atMost+aWhile, func() {
		// Go stops none.
		s.line(ctx, slog.LevelWarn, "the work of a subscriber goes on after its time")
	})
	said := s.orBroke(ctx, func() error { return work(ctx) })
	late.Stop()
	if said != nil {
		s.line(ctx, slog.LevelError, "a subscriber did not do its work", saidOf(said)...)
	}
	for _, ended := range slices.Backward(followers) {
		_ = s.orBroke(ctx, func() error { ended(End{Err: named(said)}); return nil })
	}
}

func (s *subscription) orBroke(ctx context.Context, do func() error) (err error) {
	defer func() {
		if recover() != nil {
			logPanic(ctx, "data", s.delivery.Data)
			err = connect.NewError(connect.CodeInternal, "The subscriber broke.")
		}
	}()
	return do()
}

func (s *subscription) line(ctx context.Context, level slog.Level, says string, more ...any) {
	slog.Log(ctx, level, says, append([]any{"part", "unisono/subscribe", "data", s.delivery.Data, "subscriber", s.delivery.Subscriber}, more...)...)
}

// nameOf gives the function its name in the code, so that the log can say who has subscribed.
func nameOf(function any) string {
	return strings.TrimSuffix(runtime.FuncForPC(reflect.ValueOf(function).Pointer()).Name(), "-fm")
}

// saidOf is what the log may say of an error: of one of Connect its code and its name, of another one the types, and never
// its words, which may quote the data.
func saidOf(why error) []any {
	said := problem.Find(why)
	if said == nil {
		return []any{"types", typesOf(why)}
	}
	return append([]any{"code", said.Code().String(), "name", ProblemName(why)}, unreached(why)...)
}

// ends are the two moments at the end of a program.
type ends struct {
	// hearing ends first: nothing more comes from other programs. publishing ends when all is done that was published.
	hearing, publishing       context.Context //nolint:containedctx // They live as long as the program.
	endHearing, endPublishing context.CancelFunc
}

func newEnds() (its ends) {
	its.hearing, its.endHearing = context.WithCancel(context.Background())
	its.publishing, its.endPublishing = context.WithCancel(context.Background())
	return its
}

// Finish ends the subscriptions of the program and the streams of its methods: first nothing more comes from other programs,
// and nothing more goes to agents that hear events over a stream. Then the subscribers do all that was published in this
// one, also by one of them meanwhile, and then whoever listens from outside gets the rest and the end. It gives an error when
// ctx ends before that, which says what is left.
//
// [Program.Serve] does it by itself. It is for a test, and for a program that has a server of its own:
//
//	server.RegisterOnShutdown(func() { _ = program.Finish(ctx) })
func (p *Program) Finish(ctx context.Context) error {
	p.ends.endHearing()
	isDone := noneLeft(ctx, &p.places.atWork)
	// What is left now is thrown away with the end of the streams.
	left := p.places.atWork.Load()
	p.ends.endPublishing()
	if noneLeft(ctx, &p.streams.calls) && isDone {
		return nil
	}
	return fmt.Errorf("%d calls and messages are not done, and %d streams go on: %w", left, p.streams.calls.Load(), ctx.Err())
}
