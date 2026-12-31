// Package telemetry sends what a program does, for whoever has to find out later: each call is a step in a chain that
// goes through all programs, and a line of the log belongs to the step in which it was written. Both go to a collector of
// OpenTelemetry at the one address that the program names, by OTLP over HTTP.
//
//	sends, err := telemetry.Start(telemetry.Settings{Address: "http://localhost:4318", Name: "library", Version: "1.0.0"})
//	if err != nil {
//		return err
//	}
//	defer sends.Finish()
//	slog.SetDefault(slog.New(unisono.NewLogHandler(sends.LogHandler(slog.NewTextHandler(os.Stdout, nil)))))
//	extensions := []unisono.Extension{sends.Calls(), unisono.LogCalls()} // and then the others
//
// What goes there: of a call its method, how it ended, how long it took and the address of the neighbour. The same of a
// question to the issuer of the tokens, with the path in place of a method. Of the log what the program itself writes.
// Never what a call or an answer holds, no token, and no header but those of the chain, `traceparent` and `tracestate`.
//
// A step of the logic is one of OpenTelemetry, made by whoever makes the step around it, and it goes along with all that
// is said of it. Outside of any call it begins with [Telemetry.TracerProvider].
//
//	ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("library").Start(ctx, "look at the shelf")
//	defer step.End()
//
// When the collector is not there, no call waits and none fails. What cannot be sent is lost, and a line of the log tells
// how much. The variables `OTEL_…` change nothing.
package telemetry

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"strings"
	"time"

	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/exporters/otlp/otlplog/otlploghttp"
	"go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracehttp"
	sdklog "go.opentelemetry.io/otel/sdk/log"
	"go.opentelemetry.io/otel/sdk/resource"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
	"go.opentelemetry.io/otel/trace"

	"github.com/amsokol/unisono/library/go/unisono"
)

// toWait is how long the program waits for the last of it when it ends, and the collector for each time.
const toWait = 5 * time.Second

// Settings say where it goes and in whose name.
type Settings struct {
	// Address is that of the collector, such as `http://localhost:4318`. The steps go to `/v1/traces` there, and the
	// lines to `/v1/logs`.
	Address string
	// Name and Version are those of the program.
	Name, Version string
	// Attributes say more about the program, by the names that OpenTelemetry has for it, such as
	// `deployment.environment.name`.
	Attributes map[string]string
}

// An Option sets what [Start] has otherwise by itself.
type Option func(*options)

type options struct{ share float64 }

// WithShareOfNewChains records only so many of the chains that begin in this program, from 0.0 to 1.0, instead of all. Of
// a chain that comes from another one, that one has decided. The lines all go.
func WithShareOfNewChains(share float64) Option { return func(o *options) { o.share = share } }

// Telemetry is the way to the collector. It works beside the calls.
type Telemetry struct {
	steps *sdktrace.TracerProvider
	lines *sdklog.LoggerProvider
	ways  []*way
}

// Start opens the way. The collector need not be there yet. It gives an error when the settings cannot be used.
func Start(settings Settings, changes ...Option) (*Telemetry, error) {
	set := options{share: 1}
	for _, change := range changes {
		change(&set)
	}
	there, err := url.Parse(settings.Address)
	if err != nil || there.Scheme != "http" || there.Hostname() == "" || there.User != nil || strings.ContainsAny(settings.Address, "?#") {
		// It is not repeated: it may hold a password.
		return nil, errors.New("the address of the collector looks like http://localhost:4318, without https, a name, a password or a question")
	}
	// The other way round what is no number would pass: it is neither less nor more.
	if !(set.share >= 0 && set.share <= 1) {
		return nil, fmt.Errorf("the share of new chains goes from 0.0 to 1.0, and this is %v", set.share)
	}
	program, err := described(settings)
	if err != nil {
		return nil, fmt.Errorf("the way to the collector: %w", err)
	}
	client, err := newSender(program)
	if err != nil {
		return nil, fmt.Errorf("the way to the collector: %w", err)
	}
	address := strings.TrimRight(settings.Address, "/")
	steps, stepsWay, err := stepsTo(address, client, program, set.share)
	if err != nil {
		return nil, fmt.Errorf("the way to the collector: %w", err)
	}
	lines, linesWay, err := linesTo(address, client, program)
	if err != nil {
		return nil, fmt.Errorf("the way to the collector: %w", err)
	}
	return &Telemetry{steps: steps, lines: lines, ways: []*way{stepsWay, linesWay}}, nil
}

// described is what each message says of the program.
func described(settings Settings) (*resource.Resource, error) {
	var said []attribute.KeyValue
	for name, value := range settings.Attributes {
		said = append(said, attribute.String(name, value))
	}
	said = append(said, attribute.String("service.name", settings.Name), attribute.String("service.version", settings.Version))
	return resource.New(context.Background(), resource.WithTelemetrySDK(), resource.WithAttributes(said...))
}

// Here and below all is said that a variable of the environment could say otherwise.

func stepsTo(address string, client *http.Client, program *resource.Resource, share float64) (*sdktrace.TracerProvider, *way, error) {
	exporter, err := otlptracehttp.New(context.Background(),
		otlptracehttp.WithEndpointURL(address+"/v1/traces"), otlptracehttp.WithHTTPClient(client),
		otlptracehttp.WithEncoding(otlptracehttp.EncodingProtobuf), otlptracehttp.WithCompression(otlptracehttp.NoCompression),
		otlptracehttp.WithHeaders(nil), otlptracehttp.WithTimeout(toWait), otlptracehttp.WithTLSClientConfig(nil),
		otlptracehttp.WithRetry(again))
	if err != nil {
		return nil, nil, err
	}
	way := &way{what: "steps"}
	return sdktrace.NewTracerProvider(
		sdktrace.WithSpanProcessor(steps(exporter, way)), sdktrace.WithResource(program),
		sdktrace.WithSampler(sdktrace.ParentBased(sdktrace.TraceIDRatioBased(share))),
		sdktrace.WithRawSpanLimits(sdktrace.SpanLimits{
			AttributeValueLengthLimit: sdktrace.DefaultAttributeValueLengthLimit, AttributeValueDepthLimit: sdktrace.DefaultAttributeValueDepthLimit,
			AttributeCountLimit: sdktrace.DefaultAttributeCountLimit, EventCountLimit: sdktrace.DefaultEventCountLimit,
			LinkCountLimit: sdktrace.DefaultLinkCountLimit, AttributePerEventCountLimit: sdktrace.DefaultAttributePerEventCountLimit,
			AttributePerLinkCountLimit: sdktrace.DefaultAttributePerLinkCountLimit,
		}),
		// What a panic says may be what nobody else should see.
		sdktrace.WithoutPanicRecording(),
	), way, nil
}

func linesTo(address string, client *http.Client, program *resource.Resource) (*sdklog.LoggerProvider, *way, error) {
	exporter, err := otlploghttp.New(context.Background(),
		otlploghttp.WithEndpointURL(address+"/v1/logs"), otlploghttp.WithHTTPClient(client),
		otlploghttp.WithCompression(otlploghttp.NoCompression), otlploghttp.WithHeaders(nil), otlploghttp.WithTimeout(toWait),
		otlploghttp.WithTLSClientConfig(nil), otlploghttp.WithRetry(otlploghttp.RetryConfig(again)))
	if err != nil {
		return nil, nil, err
	}
	way := &way{what: "lines"}
	return sdklog.NewLoggerProvider(
		sdklog.WithProcessor(names{}), sdklog.WithProcessor(lines(exporter, way)), sdklog.WithResource(program),
		sdklog.WithAttributeCountLimit(sdktrace.DefaultAttributeCountLimit),
		sdklog.WithAttributeValueLengthLimit(sdktrace.DefaultAttributeValueLengthLimit),
		sdklog.WithAttributeValueDepthLimit(sdktrace.DefaultAttributeValueDepthLimit),
	), way, nil
}

// Calls is the extension that makes a step of each call: of one that the program answers, wherever it comes from, and of
// one that goes out to a neighbour. It has no options. It stands before all others, so that a chain begins with it, and
// what the others do and refuse is a part of the step.
func (t *Telemetry) Calls() unisono.Extension { return calls{tracer: t.steps.Tracer(scope)} }

// TracerProvider is that of OpenTelemetry, for what the program does outside of any call, such as a job of the night, and
// for a library that wants one. In a call the context has it.
func (t *Telemetry) TracerProvider() trace.TracerProvider { return t.steps }

// LogHandler gives each line that this handler takes to the collector too, with the step in which it was written: that of
// the context, `slog.InfoContext(ctx, …)`. The line goes there as it was written, also what the handler itself changes or
// leaves out, as with ReplaceAttr. What a [slog.LogValuer] says of itself holds in both.
func (t *Telemetry) LogHandler(next slog.Handler) slog.Handler {
	return slog.NewMultiHandler(next, newLineHandler(t.lines, next))
}

// Finish sends what is left, and gives up after 5 seconds. A program waits for it as the last thing that it does: what
// comes afterwards is lost.
func (t *Telemetry) Finish() {
	ctx, end := context.WithTimeout(context.Background(), toWait)
	defer end()
	sent := make(chan error, 2)
	go func() { sent <- t.steps.Shutdown(ctx) }()
	go func() { sent <- t.lines.Shutdown(ctx) }()
	isAll := errors.Join(<-sent, <-sent) == nil
	for _, way := range t.ways {
		isAll = isAll && !way.isClosed.Load()
	}
	if !isAll {
		tell(slog.LevelWarn, "the last steps and lines did not reach the collector of OpenTelemetry")
	}
}
