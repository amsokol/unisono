package telemetry

import (
	"bytes"
	"context"
	"errors"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"testing"

	"go.opentelemetry.io/otel/log"
	sdklog "go.opentelemetry.io/otel/sdk/log"
	"go.opentelemetry.io/otel/sdk/resource"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
	"google.golang.org/protobuf/encoding/protowire"
)

// waits takes nothing until it is let go, and then says this.
type waits struct {
	stands sync.Mutex
	taken  int
	says   error
}

func (w *waits) take(many int) error {
	w.stands.Lock()
	defer w.stands.Unlock()
	w.taken += many
	return w.says
}

func (w *waits) ExportSpans(_ context.Context, steps []sdktrace.ReadOnlySpan) error {
	return w.take(len(steps))
}

func (w *waits) Export(_ context.Context, lines []sdklog.Record) error { return w.take(len(lines)) }

func (*waits) Shutdown(context.Context) error { return nil }

func (*waits) ForceFlush(context.Context) error { return nil }

// said takes what the log writes while the test goes on.
func said(t *testing.T) *bytes.Buffer {
	t.Helper()
	text, before := &bytes.Buffer{}, slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(text, nil)))
	t.Cleanup(func() { slog.SetDefault(before) })
	return text
}

// The SDK would drop them in silence.
func TestMoreThanThereArePlacesAreLostAndTold(t *testing.T) { //nolint:paralleltest // It reads the log.
	for what, start := range map[string]func(*waits, *way) (give func(), flush func(context.Context) error){
		"steps": func(takes *waits, way *way) (func(), func(context.Context) error) {
			provider := sdktrace.NewTracerProvider(sdktrace.WithSpanProcessor(steps(takes, way)))
			tracer := provider.Tracer("test")
			return func() {
				_, step := tracer.Start(context.Background(), "a step")
				step.End()
			}, provider.ForceFlush
		},
		"lines": func(takes *waits, way *way) (func(), func(context.Context) error) {
			provider := sdklog.NewLoggerProvider(sdklog.WithProcessor(lines(takes, way)))
			return func() { provider.Logger("test").Emit(context.Background(), log.Record{}) }, provider.ForceFlush
		},
	} {
		t.Run(what, func(t *testing.T) {
			told, takes, way := said(t), &waits{}, &way{what: what}
			give, flush := start(takes, way)
			takes.stands.Lock()
			for range places + 100 {
				give()
			}
			takes.stands.Unlock()
			flushed := func(expected int) {
				t.Helper()
				if err := flush(t.Context()); err != nil || takes.taken != expected {
					t.Errorf("%d are taken, %v", takes.taken, err)
				}
			}
			flushed(places)
			if text := told.String(); !strings.Contains(text, `msg="there were more of them than can be sent" part=unisono/telemetry what=`+what+" lost=100") {
				t.Error(text)
			}
			// There are places again.
			give()
			flushed(places + 1)
			if strings.Count(told.String(), "\n") != 1 {
				t.Error(told)
			}
		})
	}
}

func TestTheLogSaysOnceThatTheyAreLostAndOnceHowMany(t *testing.T) { //nolint:paralleltest // It reads the log.
	told, way := said(t), &way{what: "steps"}
	expect := func(expected string) {
		t.Helper()
		if text := told.String(); !strings.HasSuffix(text, expected) || (expected == "") != (text == "") {
			t.Errorf("expected %q, found %q", expected, text)
		}
		told.Reset()
	}
	away := errors.New("nobody is there" + strings.Repeat("!", 1000))
	way.sent(2, nil)
	expect("")
	way.sent(2, away)
	expect(`level=WARN msg="the collector of OpenTelemetry does not take them, and they are lost until it does" part=unisono/telemetry what=steps why="nobody is there` + strings.Repeat("!", 485) + "…\"\n")
	way.sent(3, away)
	expect("")
	// Nothing was sent, so nobody has taken it.
	way.sent(0, nil)
	expect("")
	way.sent(1, nil)
	expect(`level=INFO msg="the collector of OpenTelemetry takes them again" part=unisono/telemetry what=steps lost=5` + "\n")
	way.sent(1, nil)
	expect("")
}

// Go takes none for an address of this machine, so a collector of a test would not notice.
func TestNoProxyIsAsked(t *testing.T) {
	t.Parallel()
	client, err := newSender(resource.Empty())
	if err != nil {
		t.Fatal(err)
	}
	if way := client.Transport.(inTheNameOf).RoundTripper.(*http.Transport); way.Proxy != nil { //nolint:forcetypeassert // It is made so.
		t.Error("a variable of the environment may name one")
	}
}

func TestAMessageThatCannotBeReadIsNotChanged(t *testing.T) {
	t.Parallel()
	whole := protowire.AppendBytes(protowire.AppendTag(nil, 1, protowire.BytesType), protowire.AppendBytes(protowire.AppendTag(nil, 1, protowire.BytesType), []byte("a")))
	program := func([]byte) ([]byte, error) { return []byte("bc"), nil }
	inPart := func(part []byte) ([]byte, error) { return first(part, program) }
	if changed, err := first(whole, inPart); err != nil || string(changed) != "\x0a\x04\x0a\x02bc" {
		t.Errorf("%q, %v", changed, err)
	}
	for _, wrong := range []string{"\x0a", "\x0a\x05a", "\x0a\x01\x0a"} {
		if _, err := first([]byte(wrong), inPart); err == nil {
			t.Errorf("%q is read", wrong)
		}
	}
}
