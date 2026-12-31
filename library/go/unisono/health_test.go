package unisono_test

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"github.com/amsokol/unisono/library/go/unisono"
)

const (
	isUp   = `200 {"status":"UP"}`
	isDown = `503 {"status":"DOWN"}`
)

func statusOf(t *testing.T, health http.Handler) string {
	t.Helper()
	answer := httptest.NewRecorder()
	health.ServeHTTP(answer, httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/health", http.NoBody))
	if form, kept := answer.Header().Get("Content-Type"), answer.Header().Get("Cache-Control"); form != "application/json" || kept != "no-store" {
		t.Errorf("%q, %q", form, kept)
	}
	return fmt.Sprintf("%d %s", answer.Code, answer.Body)
}

// Why it is not ready is not for whoever asks. It counts the lines of the log, so it runs beside no other test.
func TestAnAnswerSaysOnlyWhetherTheProgramCanWork(t *testing.T) {
	if said := statusOf(t, unisono.Live()); said != isUp {
		t.Error(said)
	}
	for why, one := range map[string]struct {
		check func(context.Context) error
		says  string
		takes time.Duration
	}{
		"":                                    {func(context.Context) error { return nil }, isUp, 0},
		"the database of the shelves is away": {func(context.Context) error { return errors.New("the database of the shelves is away") }, isDown, 0},
		"the check broke":                     {func(context.Context) error { panic(private) }, isDown, 0},
		"the check took longer than 2s":       {func(ctx context.Context) error { <-ctx.Done(); time.Sleep(time.Millisecond); return nil }, isDown, 2 * time.Second},
	} {
		synctest.Test(t, func(t *testing.T) {
			lines := map[string]string{"level": "WARN", "part": "unisono/health", "msg": "the program is not ready", "why": why}
			before, begun := len(logged.lines(t, lines)), time.Now()
			if said := statusOf(t, unisono.Ready(one.check)); said != one.says || time.Since(begun) != one.takes {
				t.Errorf("%q: %s after %s", why, said, time.Since(begun))
			}
			if more := len(logged.lines(t, lines)) - before; (more == 1) != (why != "") {
				t.Errorf("%q: the log has %d lines of it", why, more)
			}
			time.Sleep(time.Second)
		})
	}
}

// unspeakable is an error of which nobody can say what it is.
type unspeakable struct{}

func (*unspeakable) Error() string { panic(private) }

func TestAnErrorThatBreaksEndsNothing(t *testing.T) {
	t.Parallel()
	if said := statusOf(t, unisono.Ready(func(context.Context) error { return &unspeakable{} })); said != isDown {
		t.Error(said)
	}
}

// Nobody has to sign in to ask, so asking must not cost much.
func TestOneCheckIsForAllWhoWaitForIt(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		var checks atomic.Int64
		ready := unisono.Ready(func(context.Context) error {
			time.Sleep(time.Second)
			if checks.Add(1) == 1 {
				return nil
			}
			return errors.New("it is away")
		})
		said := make(chan string, 100)
		for range cap(said) {
			go func() { said <- statusOf(t, ready) }()
		}
		for range cap(said) {
			if one := <-said; one != isUp {
				t.Error(one)
			}
		}
		if checks.Load() != 1 {
			t.Errorf("%d checks", checks.Load())
		}
		if one := statusOf(t, ready); one != isDown {
			t.Errorf("a later one is not checked anew: %s", one)
		}
	})
}

// Go stops no goroutine, and each new one would take memory for as long as the database hangs.
func TestNoCheckBeginsBesideOneThatDoesNotEnd(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		var checks atomic.Int64
		goes := make(chan struct{})
		ready := unisono.Ready(func(context.Context) error {
			if checks.Add(1) == 1 {
				<-goes
				return errors.New("it was away")
			}
			return nil
		})
		for range 3 {
			begun := time.Now()
			if said := statusOf(t, ready); said != isDown || time.Since(begun) != 2*time.Second {
				t.Errorf("%s after %s", said, time.Since(begun))
			}
		}
		if checks.Load() != 1 {
			t.Errorf("%d checks", checks.Load())
		}
		close(goes)
		synctest.Wait()
		if said := statusOf(t, ready); said != isUp {
			t.Errorf("what is old is told: %s", said)
		}
	})
}

// Whoever asks next would else hear of the check before that all is well, and the one after them again that it is not.
func TestACheckThatAlwaysTakesTooLongIsNeverGood(t *testing.T) {
	t.Parallel()
	synctest.Test(t, func(t *testing.T) {
		ready := unisono.Ready(func(context.Context) error { time.Sleep(3 * time.Second); return nil })
		for range 6 {
			if said := statusOf(t, ready); said != isDown {
				t.Error(said)
			}
		}
		time.Sleep(3 * time.Second)
	})
}
