package unisono

import (
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/structpb"
)

// Whoever calls has begun to count a little earlier, so they may be gone before the time is over here.
func TestWhoeverGoesJustBeforeTheEndHasWaitedToTheEnd(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		for _, one := range []struct {
			until, goes time.Duration
			code        connect.Code
		}{
			{time.Second, 940 * time.Millisecond, connect.CodeCanceled},
			{time.Second, 960 * time.Millisecond, connect.CodeDeadlineExceeded},
			{time.Second, time.Hour, connect.CodeDeadlineExceeded},
			{100 * time.Millisecond, 90 * time.Millisecond, connect.CodeCanceled},
			{100 * time.Millisecond, 96 * time.Millisecond, connect.CodeDeadlineExceeded},
			{time.Minute, 59900 * time.Millisecond, connect.CodeCanceled},
			{time.Minute, 59960 * time.Millisecond, connect.CodeDeadlineExceeded},
			{time.Hour, 0, connect.CodeCanceled},
		} {
			ctx, end := context.WithTimeout(t.Context(), one.until)
			followers := newFollowers(ctx, "/a")
			time.Sleep(one.goes)
			end()
			heard := 0
			followers.add(func(how End) {
				heard++
				if !how.Stopped || how.Err.Code() != one.code {
					t.Errorf("after %s of %s: %v", one.goes, one.until, how)
				}
			})
			followers.ended(ended(ctx.Err()))
			followers.ended(nil)
			if heard != 1 {
				t.Errorf("it hears %d times of the end", heard)
			}
			// What broke while nobody waited any more has broken all the same.
			followers = newFollowers(ctx, "/a")
			followers.add(func(how End) {
				if how.Stopped || how.Err.Code() != connect.CodeInternal {
					t.Errorf("%v", how)
				}
			})
			followers.ended(connect.NewError(connect.CodeInternal, "The call broke."))
		}
	})
}

// Whoever gives a call up may do so while another one waits for its answer.
func TestTheEndIsToldOnceWhoeverComesFirst(t *testing.T) {
	t.Parallel()
	for range 100 {
		followers := newFollowers(t.Context(), "/a")
		var heard atomic.Int64
		followers.add(func(End) { heard.Add(1) })
		var all sync.WaitGroup
		for range 4 {
			all.Go(func() { followers.ended(nil) })
		}
		if all.Wait(); heard.Load() != 1 {
			t.Fatalf("it hears %d times of the end", heard.Load())
		}
	}
}

// hears notes how each call has ended.
type hears struct {
	BaseExtension

	ends *[]string
}

func (h hears) Follow(ctx context.Context, call *Call) (context.Context, func(End)) {
	return ctx, func(how End) { *h.ends = append(*h.ends, call.Path+" "+how.Code()) }
}

// The code around the methods is that of others, and it can have a mistake too. The panic goes on to the server.
func TestACallIsFollowedInWhichTheLibraryBelowBreaks(t *testing.T) {
	t.Parallel()
	var ends []string
	program := &Program{mcp: "/mcp", extensions: []Extension{hears{ends: &ends}}, bounds: usual}
	below := http.HandlerFunc(func(http.ResponseWriter, *http.Request) { panic("broken") })
	for path, handler := range map[string]http.Handler{"/mcp": program.gate(nil, below), "/a": program.arrives("/a", below)} {
		ends = nil
		why := func() (why any) {
			defer func() { why = recover() }()
			handler.ServeHTTP(httptest.NewRecorder(), httptest.NewRequestWithContext(t.Context(), http.MethodPost, path, nil))
			return nil
		}()
		if why != "broken" || !slices.Equal(ends, []string{path + " internal"}) {
			t.Errorf("%s: %v, %q", path, why, ends)
		}
	}
}

func TestOnlySoMuchOfAnAnswerIsKept(t *testing.T) {
	t.Parallel()
	for size, code := range map[int]connect.Code{100: connect.CodeNotFound, 2 * kept: connect.CodeInvalidArgument} {
		answer := &answered{ResponseWriter: httptest.NewRecorder()}
		answer.WriteHeader(http.StatusNotFound)
		body := `{"code":"not_found","message":"` + strings.Repeat("a", size) + `"}`
		for part := range slices.Chunk([]byte(body), 1000) {
			if _, err := answer.Write(part); err != nil {
				t.Fatal(err)
			}
		}
		if said := answer.err(); said.Code() != code || answer.body.Len() > kept {
			t.Errorf("%d: %v of %d bytes", size, said.Code(), answer.body.Len())
		}
	}
}

// A hundred at once, and ten seconds for whoever finds no place.
func TestAProgramHasPlacesByItself(t *testing.T) {
	t.Parallel()
	program, err := NewProgram("library", "0.0.0", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if places := program.places; cap(places.free) != 100 || places.toWait != 10*time.Second {
		t.Errorf("%d places, %s to wait", cap(places.free), places.toWait)
	}
}

// Eight times the message, and never less than 32 MiB.
func TestThePartsOfALargerMessageMayTakeMoreMemory(t *testing.T) {
	t.Parallel()
	for message, parts := range map[int]int{0: 32 << 20, 1000: 32 << 20, 4 << 20: 32 << 20, 5 << 20: 40 << 20, math.MaxInt: math.MaxInt} {
		if said := (bounds{message: message}).parts(); said != parts {
			t.Errorf("%d: %d", message, said)
		}
	}
}

// Connect takes no longer number either.
func TestTheTimeOfAMessageHasTenDigits(t *testing.T) {
	t.Parallel()
	program := &Program{bounds: usual}
	for said, is := range map[string]time.Duration{
		"1000": time.Second, "9999999999": usual.atMost,
		"00000001000": usual.usually, "-1": usual.usually, "soon": usual.usually, "": usual.usually,
	} {
		request := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/mcp", nil)
		request.Header.Set(timeHeader, said)
		ctx, end := program.inTimeOfMessage(request)
		until, _ := ctx.Deadline()
		if left := time.Until(until); left > is || left < is-time.Second {
			t.Errorf("%q: %s", said, left)
		}
		end()
	}
}

func TestAnErrorThatIsNotOfConnectHasOneCodeForAll(t *testing.T) {
	t.Parallel()
	for _, one := range []struct {
		err  error
		code connect.Code
	}{
		{fmt.Errorf("the shelf: %w", context.Canceled), connect.CodeCanceled},
		{fmt.Errorf("the shelf: %w", context.DeadlineExceeded), connect.CodeDeadlineExceeded},
		{errors.New("the shelf is gone"), connect.CodeUnknown},
		{fmt.Errorf("the shelf: %w", connect.NewError(connect.CodeNotFound, "")), connect.CodeNotFound},
	} {
		if said := named(one.err); said.Code() != one.code || said.Message() != "" || !errors.Is(one.err, said) && !errors.Is(said, one.err) {
			t.Errorf("%v: %v", one.err, said)
		}
	}
}

// A newer program may send what this one does not know, and the logic sees that there is more.
func TestAMessageIsHandedOverAsItCame(t *testing.T) {
	t.Parallel()
	came := structpb.NewStringValue("Dracula")
	came.ProtoReflect().SetUnknown([]byte{0x78, 1})
	to := &structpb.Value{}
	held := &held{request: came}
	if err := held.Receive(to); err != nil || !proto.Equal(to, came) {
		t.Errorf("%v, %v", to, err)
	}
	if err := held.Receive(to); !errors.Is(err, io.EOF) {
		t.Errorf("there is a second one: %v", err)
	}
}
