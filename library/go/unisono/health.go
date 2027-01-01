package unisono

import (
	"context"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"sync"
	"time"
)

// Live says that the program runs, for the system that runs it: `{"status":"UP"}`. It says nothing of what the program
// needs: to start it anew would not bring that back. An application puts it at the address that it wants, or does not
// have it:
//
//	routes.Handle("GET /health/live", unisono.Live())
//	routes.Handle("GET /health/ready", unisono.Ready(database.PingContext))
func Live() http.Handler {
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) { saysStatus(writer, request, true) })
}

// Ready says that the program can do its work, when this check gives no error within 2 seconds, and otherwise 503 and
// `{"status":"DOWN"}`. Why it cannot is written into the log alone: anybody who reaches the program may ask. However many
// ask at once, one check is at work, and its answer is for all who have asked before its end.
//
// The check looks at what is the program's own, such as its database, and not at its neighbours: one that is away would
// take all others with it. Its context ends after the 2 seconds.
func Ready(check func(context.Context) error) http.Handler {
	ready := &readiness{check: check}
	return http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		checked := ready.checked()
		<-checked.done
		saysStatus(writer, request, checked.isUp)
	})
}

// toCheck is how long a check may take. Whoever asks waits only a few seconds, and takes no answer for a dead program.
const toCheck = 2 * time.Second

var tookTooLong = fmt.Sprintf("the check took longer than %s", toCheck)

type readiness struct {
	check func(context.Context) error

	mu   sync.Mutex
	last *checked
	// goesOn is a check that has not ended in its time. No other is begun beside it.
	goesOn chan verdict
}

// checked is one check. It is done in time, also when the check does not look at its context and goes on.
type checked struct {
	done chan struct{}
	isUp bool
}

// A verdict says why the program is not ready, unless it is.
type verdict struct {
	isUp bool
	why  string
}

func (r *readiness) checked() *checked {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.last != nil {
		select {
		case <-r.last.done:
		default:
			return r.last
		}
	}
	r.last = &checked{done: make(chan struct{})}
	go r.look(r.last)
	return r.last
}

// begins lets the check begin. It belongs to nobody who asks: the next one waits for it too.
func (r *readiness) begins() chan verdict {
	said := make(chan verdict, 1)
	go func() {
		ctx, end := context.WithTimeout(context.Background(), toCheck)
		defer end()
		how := verdict{why: "the check broke"}
		defer func() {
			if why := recover(); why != nil {
				logPanic(ctx, "method", "")
			}
			said <- how
		}()
		switch err := r.check(ctx); {
		case err != nil:
			// Also this may break.
			how.why = err.Error()
		case ctx.Err() != nil:
			// Whoever has begun to wait since would else hear that all is well.
			how.why = tookTooLong
		default:
			how = verdict{isUp: true}
		}
	}()
	return said
}

func (r *readiness) look(at *checked) {
	defer close(at.done)
	select {
	case <-r.goesOn:
		// What it has found out may be old.
		r.goesOn = nil
	default:
	}
	if r.goesOn == nil {
		r.goesOn = r.begins()
	}
	late := time.NewTimer(toCheck)
	defer late.Stop()
	how := verdict{why: tookTooLong}
	select {
	case how = <-r.goesOn:
		r.goesOn = nil
	case <-late.C:
	}
	if at.isUp = how.isUp; !at.isUp {
		slog.Warn("the program is not ready", "part", "unisono/health", "why", how.why)
	}
}

func saysStatus(writer http.ResponseWriter, request *http.Request, isUp bool) {
	// Nobody waits for what whoever asks still has to say.
	_, answer := newArrival(writer, request, light, usual.atMost)
	status, word := http.StatusOK, "UP"
	if !isUp {
		status, word = http.StatusServiceUnavailable, "DOWN"
	}
	answer.Header().Set("Cache-Control", "no-store")
	answer.Header().Set("Content-Type", "application/json")
	answer.WriteHeader(status)
	_, _ = io.WriteString(answer, `{"status":"`+word+`"}`)
}
