package unisono

import (
	"context"
	"errors"
	"log/slog"
	"slices"
	"time"

	"connectrpc.com/connect/v2"
)

// LogCalls is the extension that writes a line for each call, however it ends, and gives a number to one that
// brings none. The number goes along to the neighbours. It has no options.
//
// The line says the number, the method, how the call ended and how long it took. The address of MCP has one only
// when a message there ends badly: a tool has the line of its method. That every other line which is written
// during a call has its number and its method too, [NewLogHandler] sees to.
//
// One that sends the steps of a call somewhere stands outside of it: that one begins the chain.
func LogCalls(details ...LogDetail) Extension {
	calls := logCalls{}
	for _, add := range details {
		add(&calls)
	}
	return calls
}

// A LogDetail is what the lines of [LogCalls] say besides.
type LogDetail func(*logCalls)

// WithWrongFields writes also which fields of an input break the contract, and which rules, such as
// `title: string.max_len`. Never what stands in them.
func WithWrongFields() LogDetail { return func(calls *logCalls) { calls.wrongFields = true } }

type logCalls struct {
	BaseExtension

	wrongFields bool
}

func (l logCalls) Follow(ctx context.Context, call *Call) (context.Context, func(End)) {
	begun, trace := time.Now(), belongs(ctx, call.Header)
	ctx = context.WithValue(withTrace(ctx, trace), inLogKey{}, inLog{call.Path, trace.ID})
	return ctx, func(how End) {
		if how.Err == nil && call.Method == nil {
			return
		}
		said := "answered"
		if how.Stopped {
			said = "stopped"
		}
		line := []slog.Attr{
			slog.String("part", "unisono/log"), slog.String("method", call.Path), slog.String("trace", trace.ID),
			slog.String("code", how.Code()), slog.Float64("ms", float64(time.Since(begun).Microseconds())/1000),
		}
		if wrong := wrongFields(""); l.wrongFields && how.Err != nil && errors.As(how.Err, &wrong) {
			line = append(line, slog.String("wrong", string(wrong)))
		}
		slog.LogAttrs(ctx, slog.LevelInfo, said, line...)
	}
}

func (logCalls) Send(ctx context.Context, header *connect.Header) error {
	// An extension that has made a step of the call has written it.
	if trace, has := TraceOf(ctx); has && !header.Has(traceParent) {
		trace.write(header)
	}
	return nil
}

// inLog is what each line of a call has.
type inLog struct{ method, trace string }

type inLogKey struct{}

// NewLogHandler goes around a handler of log/slog, and gives each line that is written with the context of a call,
// `slog.InfoContext(ctx, …)`, its method and its number, as `method` and `trace`. The number is there when the
// program has [LogCalls]. A line that says one of them itself keeps it. Neither goes into a group that the
// logger has opened.
func NewLogHandler(handler slog.Handler) slog.Handler {
	return &logHandler{Handler: handler, top: handler}
}

type logHandler struct {
	slog.Handler

	// The handler from before the first group, and all that the logger has been given since.
	top   slog.Handler
	since []func(slog.Handler) slog.Handler
	says  says
}

// says is which of the two somebody has said already.
type says struct{ method, trace bool }

func (s *says) hear(attribute slog.Attr) {
	s.method = s.method || attribute.Key == "method"
	s.trace = s.trace || attribute.Key == "trace"
}

func (h *logHandler) Handle(ctx context.Context, line slog.Record) error {
	call, has := callOf(ctx)
	if !has {
		return h.Handler.Handle(ctx, line)
	}
	said := h.says
	if len(h.since) == 0 {
		line.Attrs(func(attribute slog.Attr) bool { said.hear(attribute); return true })
	}
	var more []slog.Attr
	if !said.method {
		more = append(more, slog.String("method", call.method))
	}
	if !said.trace && call.trace != "" {
		more = append(more, slog.String("trace", call.trace))
	}
	if len(h.since) == 0 {
		// Another handler may have the same line.
		line = line.Clone()
		line.AddAttrs(more...)
		return h.Handler.Handle(ctx, line)
	}
	// log/slog has no way out of a group, so both are given to the handler from before it.
	handler := h.top.WithAttrs(more)
	for _, change := range h.since {
		handler = change(handler)
	}
	return handler.Handle(ctx, line)
}

// callOf is the call that is answered with this context: [LogCalls] has put it there, and connect-go knows its method.
func callOf(ctx context.Context) (inLog, bool) {
	if call, has := ctx.Value(inLogKey{}).(inLog); has {
		return call, true
	}
	info, has := connect.CallInfoForServerContext(ctx)
	if !has {
		return inLog{}, false
	}
	return inLog{method: info.Spec.Procedure}, true
}

func (h *logHandler) WithAttrs(attributes []slog.Attr) slog.Handler {
	if len(h.since) > 0 {
		return h.with(func(handler slog.Handler) slog.Handler { return handler.WithAttrs(attributes) })
	}
	given := h.Handler.WithAttrs(attributes)
	changed := &logHandler{Handler: given, top: given, says: h.says}
	for _, attribute := range attributes {
		changed.says.hear(attribute)
	}
	return changed
}

func (h *logHandler) WithGroup(name string) slog.Handler {
	if name == "" {
		return h
	}
	return h.with(func(handler slog.Handler) slog.Handler { return handler.WithGroup(name) })
}

func (h *logHandler) with(change func(slog.Handler) slog.Handler) slog.Handler {
	return &logHandler{Handler: change(h.Handler), top: h.top, since: append(slices.Clone(h.since), change), says: h.says}
}
