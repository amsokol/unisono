package unisono_test

import (
	"context"
	"errors"
	"io"
	"slices"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// What stands around a method that streams.

// standsAround does this around the beginning of a stream.
type standsAround struct {
	unisono.BaseExtension

	does func(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error)
}

func (s standsAround) InterceptUnary(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	return s.does(ctx, call, request, next)
}

type (
	stream = booksv1.BooksServiceWatchReturnsServerStream
	read   = booksv1.BooksServiceWatchReturnsClientStream
)

// listensTo asks for the stream and gives all that comes, and how it ends.
func listensTo(ctx context.Context, client *connect.Client) (got []string, err error) {
	from, err := booksv1.NewBooksServiceClient(client).WatchReturns(ctx, &booksv1.WatchReturnsRequest{})
	if err != nil {
		return nil, err
	}
	defer func() { _ = from.Close() }()
	return theRest(from)
}

func theRest(from read) (got []string, err error) {
	for {
		one, err := from.Receive()
		if err != nil {
			return got, err
		}
		got = append(got, one.GetReturned().GetEventId())
	}
}

// The extensions are done when the stream begins, and hear of its end.
func TestTheExtensionsStandAroundTheBeginningOfAStream(t *testing.T) {
	t.Parallel()
	noted, goes := &seen{}, make(chan struct{}, 10)
	program := around(t, follows{seen: noted}, standsAround{does: func(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
		answer, err := next(ctx, request)
		if empty, is := answer.(*booksv1.WatchReturnsResponse); !is || empty.HasReturned() || !call.Method.Streams() {
			noted.note("it gets another answer")
		}
		noted.note("it is done")
		call.ResponseHeader.Set("Shelf", "3")
		return answer, err
	}})
	books := loops{does: func(_ context.Context, to stream) error {
		for _, id := range []string{"1", "2"} {
			if err := to.Send(telling(id)); err != nil {
				return err
			}
			noted.note("it has sent " + id)
			<-goes
		}
		return connect.NewError(connect.CodeNotFound, "No more.")
	}}
	for how, client := range everyWay(t, program, component(t, program, books.component)) {
		if strings.Contains(how, "MCP") {
			continue
		}
		t.Run(how, func(t *testing.T) { //nolint:paralleltest // They note into the same.
			ctx, info := connect.NewClientContext(t.Context())
			from, err := booksv1.NewBooksServiceClient(client).WatchReturns(ctx, &booksv1.WatchReturnsRequest{})
			if err != nil {
				t.Fatal(err)
			}
			if _, err := from.Receive(); err != nil {
				t.Error(err)
			}
			if said := info.ResponseHeader().Get("Shelf"); said != "3" {
				t.Errorf("the header says %q", said)
			}
			noted.expect(t, "the beginning", "it is done", "it has sent 1")
			goes <- struct{}{}
			goes <- struct{}{}
			if got, err := theRest(from); !slices.Equal(got, []string{"2"}) || connect.CodeOf(err) != connect.CodeNotFound {
				t.Errorf("then comes %q and %v", got, err)
			}
			// Whoever calls is the same program here, and hears of it too.
			out := "there " + watchReturns + " not_found"
			if how == "through memory" {
				out = "here " + watchReturns + " not_found"
			}
			noted.expect(t, "the end", "it has sent 2", watchReturns+" not_found", out)
			_ = from.Close()
		})
	}
}

func TestAnExtensionHasTheLastWordBeforeAStreamBegins(t *testing.T) {
	t.Parallel()
	for name, one := range map[string]struct {
		does func(begins func() error) error
		code connect.Code
		got  []string
	}{
		"it says no after it": {does: func(begins func() error) error {
			return errors.Join(begins(), connect.NewError(connect.CodeAborted, "Somebody was faster."))
		}, code: connect.CodeAborted},
		"it breaks after it":     {does: func(begins func() error) error { _ = begins(); panic(private) }, code: connect.CodeInternal},
		"it does not let it do":  {does: func(func() error) error { return nil }},
		"it lets it do as it is": {does: func(begins func() error) error { return begins() }, got: []string{"1"}},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			synctest.Test(t, func(t *testing.T) {
				ended := make(chan error, 1)
				program := around(t, standsAround{does: func(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
					err := one.does(func() error { _, err := next(ctx, request); return err })
					return &booksv1.WatchReturnsResponse{}, err
				}})
				books := loops{does: func(ctx context.Context, to stream) error {
					err := to.Send(telling("1"))
					ended <- ctx.Err()
					return err
				}}
				got, err := listensTo(t.Context(), program.Nearby(component(t, program, books.component)))
				if one.code == 0 && !errors.Is(err, io.EOF) || one.code != 0 && connect.CodeOf(err) != one.code || !slices.Equal(got, one.got) {
					t.Errorf("%q comes, and %v", got, err)
				}
				synctest.Wait()
				if one.code != 0 && !errors.Is(<-ended, context.Canceled) {
					t.Error("the method goes on")
				}
			})
		})
	}
}

// One that tries its work again, as for a database that wants it, lets the method begin anew.
func TestAnExtensionMayLetAStreamBeginAgain(t *testing.T) {
	t.Parallel()
	program := around(t, standsAround{does: func(ctx context.Context, _ *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
		if answer, err := next(ctx, request); err == nil {
			return answer, nil
		}
		return next(ctx, request)
	}})
	tried := 0
	books := loops{does: func(_ context.Context, to stream) error {
		if tried++; tried == 1 {
			return connect.NewError(connect.CodeAborted, "Somebody was faster.")
		}
		return to.Send(telling("1"))
	}}
	if got, err := listensTo(t.Context(), program.Nearby(component(t, program, books.component))); !slices.Equal(got, []string{"1"}) || !errors.Is(err, io.EOF) {
		t.Errorf("%q comes, and %v", got, err)
	}
}

// brings asks a neighbour for a token before each call goes out.
type brings struct {
	unisono.BaseExtension

	from *booksv1.BooksServiceClient
}

func (b brings) Send(ctx context.Context, header *connect.Header) error {
	if *b.from == nil || header.Has("Token") {
		return nil
	}
	ctx, info := connect.NewClientContext(ctx)
	info.RequestHeader().Set("Token", "its own")
	answer, err := (*b.from).GetBook(ctx, wanted("a-book"))
	header.Set("Token", answer.GetBook().GetId())
	return err
}

// The call of an extension on the way to a neighbour is one like any other, also when a subscription asks.
func TestAnExtensionMayCallANeighbourForASubscription(t *testing.T) {
	t.Parallel()
	tokens := answersOnce(t)
	var from booksv1.BooksServiceClient
	here, there := around(t, brings{from: &from}), answers(t, "127.0.0.1:0", library(t))
	from = booksv1.NewBooksServiceClient(wayTo(t, here, tokens))
	t.Cleanup(func() { finished(t, here) })
	kept := &inbox{}
	subscribed(t, here, wayTo(t, here, there.address), kept.receive)
	awaited(t, "the beginning", func() bool { return there.listen.Load() == 1 })
}

// answersOnce gives the address of a program that answers calls.
func answersOnce(t *testing.T) string {
	t.Helper()
	program := library(t)
	return strings.TrimPrefix(open(t, program, component(t, program, logic{}.books)), "http://")
}

// The first answer comes in the time of a call, and then the method has its context for as long as somebody listens.
func TestAStreamHasNoEndOfItsOwn(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, inside := library(t), make(chan context.Context, 1)
		books := loops{does: func(ctx context.Context, to stream) error {
			inside <- ctx
			if err := to.SendHeaders(); err != nil {
				return err
			}
			<-ctx.Done()
			return ctx.Err()
		}}
		ctx, leave := context.WithCancel(t.Context())
		ended := make(chan error)
		go func() {
			_, err := listensTo(ctx, program.Nearby(component(t, program, books.component)))
			ended <- err
		}()
		its := <-inside
		if _, limited := its.Deadline(); limited {
			t.Error("it has a time")
		}
		pass(time.Hour)
		if its.Err() != nil {
			t.Error("it ends by itself")
		}
		leave()
		if err := <-ended; connect.CodeOf(err) != connect.CodeCanceled {
			t.Error(err)
		}
		synctest.Wait()
		if its.Err() == nil {
			t.Error("the method does not hear that nobody listens")
		}
	})
}

// A method that does not look at its context keeps its place, and the log says so.
func TestTheLogSaysThatAMethodStreamsForNobody(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		program, goes := library(t), make(chan struct{})
		books := loops{does: func(_ context.Context, to stream) error {
			_ = to.SendHeaders()
			<-goes
			return nil
		}}
		// Another test may make the same line at another time.
		line := map[string]string{
			"level": "WARN", "part": "unisono/work", "method": watchReturns, "time": time.Now().Add(2 * time.Second).Format(time.RFC3339),
		}
		before := len(logged.lines(t, line))
		ctx, leave := context.WithTimeout(t.Context(), time.Second)
		defer leave()
		go func() { _, _ = listensTo(ctx, program.Nearby(component(t, program, books.component))) }()
		pass(time.Minute)
		if said := logged.lines(t, line); len(said) != before+1 {
			t.Errorf("the log says %v", said)
		}
		close(goes)
	})
}
