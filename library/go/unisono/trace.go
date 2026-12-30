package unisono

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"strings"

	"connectrpc.com/connect/v2"
)

// The headers of W3C Trace Context, by which one call is known in every program that it goes through.
const traceParent, traceState = "Traceparent", "Tracestate"

// longestState is the most of `tracestate` that goes on. W3C lets a longer one be left out.
const longestState = 512

// A Trace is the place of a call in the chain of calls that it belongs to.
type Trace struct {
	// ID is the number of the chain: the same in every program that it goes through. 32 digits of the
	// hexadecimal system.
	ID string
	// The step, and what else goes on as it came.
	parent, state string
}

type traceKey struct{}

// TraceOf gives the place of the call that is answered, when an extension such as [LogCalls] has found it.
func TraceOf(ctx context.Context) (Trace, bool) {
	trace, has := ctx.Value(traceKey{}).(Trace)
	return trace, has
}

func withTrace(ctx context.Context, trace Trace) context.Context {
	return context.WithValue(ctx, traceKey{}, trace)
}

// readTrace gives the place that the headers name, and false when they name none as W3C has it.
func readTrace(header *connect.Header) (Trace, bool) {
	parts := strings.Split(header.Get(traceParent), "-")
	if len(parts) < 4 {
		return Trace{}, false
	}
	version, id, step, flags := parts[0], parts[1], parts[2], parts[3]
	isKnown := isHex(version, 2) && version != "ff" && isHex(id, 32) && isHex(step, 16) && isHex(flags, 2)
	if !isKnown || strings.Trim(id, "0") == "" || strings.Trim(step, "0") == "" {
		return Trace{}, false
	}
	trace := Trace{ID: id, parent: parentOf(id, step, flags)}
	if state := strings.Join(header.Values(traceState), ","); len(state) <= longestState {
		trace.state = state
	}
	return trace, true
}

func isHex(text string, length int) bool {
	return len(text) == length && strings.Trim(text, "0123456789abcdef") == ""
}

func parentOf(id, step, flags string) string { return "00-" + id + "-" + step + "-" + flags }

// newTrace is the place of a call that belongs to no chain. Its flags say that nobody records it.
func newTrace() Trace {
	number := make([]byte, 24)
	// It never fails: the program ends when the system has no random numbers.
	_, _ = rand.Read(number)
	id, step := hex.EncodeToString(number[:16]), hex.EncodeToString(number[16:])
	return Trace{ID: id, parent: parentOf(id, step, "00")}
}

// write names the place in the headers of the next call.
func (t Trace) write(header *connect.Header) {
	header.Set(traceParent, t.parent)
	header.Delete(traceState)
	if t.state != "" {
		header.Set(traceState, t.state)
	}
}

// belongs tells where a call belongs: inside of a step of this program that has brought it here, or behind the
// one that its headers name. When these two are of different chains, as when an agent names one in its message
// and a gateway another, the headers count.
func belongs(ctx context.Context, header *connect.Header) Trace {
	step, isInside := TraceOf(ctx)
	named, isNamed := readTrace(header)
	switch {
	case isInside && (!isNamed || step.ID == named.ID):
		return step
	case isNamed:
		return named
	default:
		return newTrace()
	}
}
