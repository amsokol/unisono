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

// TraceOf gives the place of the call that is answered, when an extension has found it, such as [LogCalls] or one that
// makes a step of each call.
func TraceOf(ctx context.Context) (Trace, bool) {
	trace, has := ctx.Value(traceKey{}).(Trace)
	return trace, has
}

// WithTrace gives the call its place. An extension that makes a step of it says so in its Follow, and then it is the
// place of all that is done inside.
func WithTrace(ctx context.Context, trace Trace) context.Context {
	return context.WithValue(ctx, traceKey{}, trace)
}

// ReadTrace gives the place that the headers name, and false when they name none as W3C Trace Context has it.
func ReadTrace(header *connect.Header) (Trace, bool) {
	parts := strings.Split(header.Get(traceParent), "-")
	if len(parts) < 4 {
		return Trace{}, false
	}
	version, id, step, flags := parts[0], parts[1], parts[2], parts[3]
	isKnown := isHex(version, 2) && version != "ff" && isHex(id, 32) && isHex(step, 16) && isHex(flags, 2)
	if !isKnown || strings.Trim(id, "0") == "" || strings.Trim(step, "0") == "" {
		return Trace{}, false
	}
	trace := Trace{ID: id, parent: parentOf(id, step, known(flags))}
	if state := strings.Join(header.Values(traceState), ","); len(state) <= longestState {
		trace.state = state
	}
	return trace, true
}

func isHex(text string, length int) bool {
	return len(text) == length && strings.Trim(text, "0123456789abcdef") == ""
}

// known are those of the flags that this version of the header has. Another one may have more, and they would be wrong in
// this one.
func known(flags string) string {
	return "0" + string("0123"[strings.IndexByte("0123456789abcdef", flags[1])%4])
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

// Write names the place in the headers of the next call, instead of one that stands there. The zero Trace is no place and
// changes nothing.
func (t Trace) Write(header *connect.Header) {
	if t == (Trace{}) {
		return
	}
	header.Set(traceParent, t.parent)
	header.Delete(traceState)
	if t.state != "" {
		header.Set(traceState, t.state)
	}
}

// Belongs tells where the call belongs in a chain, for an extension that makes a step of it in its Follow: inside of the
// step of this program that has brought it here, or behind the one that its headers name. When these two are of different
// chains, as when an agent names one in its message and a gateway another, the headers count, and broughtBy is the step.
// Each of them is the zero [Trace] when there is none.
func (c *Call) Belongs(ctx context.Context) (to, broughtBy Trace) {
	step, isInside := TraceOf(ctx)
	named, isNamed := ReadTrace(c.Header)
	switch {
	case !isInside:
		return named, Trace{}
	case isNamed && step.ID != named.ID:
		return named, step
	default:
		return step, Trace{}
	}
}
