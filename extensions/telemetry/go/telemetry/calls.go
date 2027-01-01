package telemetry

import (
	"context"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"strings"

	"connectrpc.com/connect/v2"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	"go.opentelemetry.io/otel/propagation"
	"go.opentelemetry.io/otel/trace"

	"github.com/amsokol/unisono/library/go/unisono"
)

// scope is who makes the steps.
const scope = "github.com/amsokol/unisono/extensions/telemetry/go/telemetry"

// calls makes a step of each call, named as OpenTelemetry has it for Connect:
// https://opentelemetry.io/docs/specs/semconv/rpc/connect-rpc/
type calls struct {
	unisono.BaseExtension

	tracer trace.Tracer
}

func (c calls) Follow(ctx context.Context, call *unisono.Call) (context.Context, func(unisono.End)) {
	to, broughtBy := call.Belongs(ctx)
	method := strings.TrimPrefix(call.Path, "/")
	name, is, said := method, attribute.String("rpc.method", method), attribute.String("rpc.system.name", "connectrpc")
	if call.Method == nil {
		var verb string
		name, verb = known(call.Verb)
		name += " " + call.Path
		is, said = attribute.String("http.route", call.Path), attribute.String("http.request.method", verb)
	}
	ctx, step := c.tracer.Start(trace.ContextWithRemoteSpanContext(ctx, stepAt(to)), name,
		trace.WithSpanKind(trace.SpanKindServer), trace.WithAttributes(is, said),
		// It is left out when it is no place.
		trace.WithLinks(trace.Link{SpanContext: stepAt(broughtBy)}))
	return context.WithValue(unisono.WithTrace(ctx, placeOf(ctx)), nameKey{}, is), func(how unisono.End) {
		ended(step, how, how.Err != nil && isBroken(how.Err.Code()))
	}
}

func (c calls) FollowOut(ctx context.Context, call *unisono.Outgoing) (context.Context, func(unisono.End)) {
	// The logic may have made a step of its own in that of the call.
	if here, has := unisono.TraceOf(ctx); has && !trace.SpanContextFromContext(ctx).IsValid() {
		ctx = trace.ContextWithRemoteSpanContext(ctx, stepAt(here))
	}
	method := strings.TrimPrefix(call.Path, "/")
	said := []attribute.KeyValue{attribute.String("rpc.system.name", "connectrpc"), attribute.String("rpc.method", method)}
	if there, err := url.Parse(call.Address); err == nil && there.Host != "" {
		said = append(said, attribute.String("server.address", there.Hostname()), attribute.Int("server.port", portOf(there)))
	}
	ctx, step := c.tracer.Start(ctx, method, trace.WithSpanKind(trace.SpanKindClient), trace.WithAttributes(said...))
	place := placeOf(ctx)
	place.Write(call.Header)
	return unisono.WithTrace(ctx, place), func(how unisono.End) { ended(step, how, how.Err != nil) }
}

// FollowDelivery makes a step of what one subscriber does with a message, in that of whoever has published it. It is named
// like those of messages: https://opentelemetry.io/docs/specs/semconv/messaging/messaging-spans/
func (c calls) FollowDelivery(ctx context.Context, delivery *unisono.Delivery) (context.Context, func(unisono.End)) {
	const does = "process"
	is := attribute.String("messaging.destination.name", delivery.Data)
	if here, has := unisono.TraceOf(ctx); has {
		ctx = trace.ContextWithRemoteSpanContext(ctx, stepAt(here))
	}
	ctx, step := c.tracer.Start(ctx, does+" "+delivery.Data, trace.WithSpanKind(trace.SpanKindConsumer), trace.WithAttributes(
		is, attribute.String("messaging.system.name", "unisono"), attribute.String("messaging.operation.name", does),
		attribute.String("messaging.operation.type", does), attribute.String("code.function.name", delivery.Subscriber)))
	return context.WithValue(unisono.WithTrace(ctx, placeOf(ctx)), nameKey{}, is), func(how unisono.End) { finished(step, how, how.Err != nil) }
}

func portOf(there *url.URL) int {
	if port, err := strconv.Atoi(there.Port()); err == nil {
		return port
	}
	if there.Scheme == "https" {
		return 443
	}
	return 80
}

// known gives the verb for the name of a step and for its attribute. One that HTTP does not know may be anything that a
// stranger has to say.
func known(verb string) (name, attribute string) {
	if slices.Contains([]string{
		http.MethodConnect, http.MethodDelete, http.MethodGet, http.MethodHead, http.MethodOptions, http.MethodPatch, http.MethodPost,
		http.MethodPut, http.MethodTrace,
	}, verb) {
		return verb, verb
	}
	return "HTTP", "_OTHER"
}

// isBroken tells whether the step of a call that is answered has failed. It has done well also when it says no: that there
// is no such book is no fault of the program.
func isBroken(code connect.Code) bool {
	return slices.Contains([]connect.Code{
		connect.CodeUnknown, connect.CodeDeadlineExceeded, connect.CodeUnimplemented, connect.CodeInternal, connect.CodeUnavailable,
		connect.CodeDataLoss,
	}, code)
}

// ended ends the step of a call, whose code stands there also when the step has done well.
func ended(step trace.Span, how unisono.End, hasFailed bool) {
	if how.Err != nil {
		step.SetAttributes(attribute.String("rpc.status_code", how.Code()))
	}
	finished(step, how, hasFailed)
}

func finished(step trace.Span, how unisono.End, hasFailed bool) {
	if hasFailed {
		step.SetAttributes(attribute.String("error.type", how.Code()))
		// What the error says may be of what was asked.
		step.SetStatus(codes.Error, "")
	}
	step.End()
}

// carrier are the headers of a call, as OpenTelemetry reads and writes them.
type carrier struct{ *connect.Header }

func (c carrier) Keys() []string {
	var names []string
	for name := range c.All() {
		names = append(names, name)
	}
	return names
}

// placeOf is that of the current step in its chain, as the next program hears of it.
func placeOf(ctx context.Context) unisono.Trace {
	header := &connect.Header{}
	propagation.TraceContext{}.Inject(ctx, carrier{header})
	place, _ := unisono.ReadTrace(header)
	return place
}

// stepAt is the step at this place, made here or in another program.
func stepAt(place unisono.Trace) trace.SpanContext {
	header := &connect.Header{}
	place.Write(header)
	return trace.SpanContextFromContext(propagation.TraceContext{}.Extract(context.Background(), carrier{header}))
}
