package unisono

import (
	"context"
	"fmt"
	"log/slog"
	"runtime"
	"strings"

	"connectrpc.com/connect/v2"
)

// panics makes an error like any other of a panic: it is a mistake in the code, and it ends only the call in
// which it happened. One in a goroutine that the logic has begun itself ends the whole program: Go lets
// nobody else catch it.
//
// The log says where it happened. What it says is left out: it often quotes the value that the code
// stumbled over.
func (p *Program) panics(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) (err error) {
		defer func() {
			if recover() == nil {
				return
			}
			logPanic(ctx, "method", spec.Procedure)
			err = connect.NewError(connect.CodeInternal, "The method broke.")
		}()
		return next(ctx, spec, stream)
	}
}

// logPanic is asked while a panic is caught: at a method, or at data that were published.
func logPanic(ctx context.Context, at, name string) {
	slog.ErrorContext(ctx, "a panic, which is a mistake in the code",
		"part", "unisono/panic", at, name, "place", placeOfPanic())
}

// placeOfPanic is asked while the panic is caught. Below the function of Go that panics may come more of
// Go's own, such as for a place that a list does not have. When code has caught one, to undo its work, and
// goes on with it, the first of them stands lowest.
func placeOfPanic() string {
	callers := make([]uintptr, 1024)
	frames := runtime.CallersFrames(callers[:runtime.Callers(1, callers)])
	place, broke := "unknown", false
	for {
		frame, more := frames.Next()
		switch {
		case frame.Function == "runtime.gopanic":
			broke = true
		case broke && !strings.HasPrefix(frame.Function, "runtime."):
			place, broke = fmt.Sprintf("%s:%d", frame.File, frame.Line), false
		}
		if !more {
			return place
		}
	}
}
