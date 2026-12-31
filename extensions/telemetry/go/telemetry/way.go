package telemetry

import (
	"context"
	"errors"
	"log/slog"
	"strings"
	"sync/atomic"
	"time"

	sdklog "go.opentelemetry.io/otel/sdk/log"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
)

// How many may wait, how many go at once, and how long the first of them waits for others.
const places, atOnce, toGather = 4096, 512, time.Second

// A way counts what waits to be sent. It takes a limited part of the memory, and the SDK would drop in silence what finds
// no place, and print what the collector does not take past the log.
type way struct {
	what     string
	waiting  atomic.Int64
	lost     atomic.Int64
	isClosed atomic.Bool
	hasSaid  atomic.Bool
}

// hasPlace tells whether there is one for one more.
func (w *way) hasPlace() bool {
	if w.waiting.Add(1) <= places {
		return true
	}
	w.waiting.Add(-1)
	w.lost.Add(1)
	return false
}

// sent hears that so many have been sent, or why not. The log hears of it once when it begins and once when it ends: it
// would be full of it otherwise.
func (w *way) sent(many int, why error) {
	if many == 0 {
		return
	}
	w.waiting.Add(int64(-many))
	switch {
	case why == nil:
		w.hasSaid.Store(false)
	case hasTaken(why):
		if !w.hasSaid.Swap(true) {
			tell(slog.LevelWarn, "the collector of OpenTelemetry has something to say", slog.String("what", w.what), slog.String("why", short(why.Error())))
		}
	default:
		w.lost.Add(int64(many))
		if !w.isClosed.Swap(true) {
			tell(slog.LevelWarn, "the collector of OpenTelemetry does not take them, and they are lost until it does",
				slog.String("what", w.what), slog.String("why", short(why.Error())))
		}
		return
	}
	lost := slog.Int64("lost", w.lost.Swap(0))
	if w.isClosed.Swap(false) {
		tell(slog.LevelInfo, "the collector of OpenTelemetry takes them again", slog.String("what", w.what), lost)
	} else if lost.Value.Int64() > 0 {
		tell(slog.LevelWarn, "there were more of them than can be sent", slog.String("what", w.what), lost)
	}
}

// hasTaken tells whether the collector has taken them all the same: it may say something beside, or leave out a few that it
// counts itself. The type of such an error is the exporter's own, and this is what it says of itself to others.
func hasTaken(why error) bool {
	var beside interface{ ErrorType() string }
	return errors.As(why, &beside) && beside.ErrorType() == "rejected"
}

// short leaves out the rest of a long text: the collector may answer with a whole page.
func short(text string) string {
	const longest = 500
	if len(text) <= longest {
		return text
	}
	return strings.ToValidUTF8(text[:longest], "") + "…"
}

type ofTheWay struct{}

// tell writes a line that does not go to the collector: it says how the way there is.
func tell(level slog.Level, text string, said ...slog.Attr) {
	ctx := context.WithValue(context.Background(), ofTheWay{}, true)
	slog.LogAttrs(ctx, level, text, append([]slog.Attr{slog.String("part", "unisono/telemetry")}, said...)...)
}

// steps lets them wait and sends them beside the calls.
func steps(exporter sdktrace.SpanExporter, way *way) sdktrace.SpanProcessor {
	return stepsIn{sdktrace.NewBatchSpanProcessor(stepsOut{exporter, way},
		sdktrace.WithMaxQueueSize(places), sdktrace.WithMaxExportBatchSize(atOnce),
		sdktrace.WithBatchTimeout(toGather), sdktrace.WithExportTimeout(toWait)), way}
}

type stepsIn struct {
	sdktrace.SpanProcessor

	way *way
}

func (s stepsIn) OnEnd(step sdktrace.ReadOnlySpan) {
	if s.way.hasPlace() {
		s.SpanProcessor.OnEnd(step)
	}
}

type stepsOut struct {
	sdktrace.SpanExporter

	way *way
}

func (s stepsOut) ExportSpans(ctx context.Context, steps []sdktrace.ReadOnlySpan) error {
	s.way.sent(len(steps), s.SpanExporter.ExportSpans(ctx, steps))
	return nil
}

// lines does the same with those of the log.
func lines(exporter sdklog.Exporter, way *way) sdklog.Processor {
	return linesIn{sdklog.NewBatchProcessor(linesOut{exporter, way},
		sdklog.WithMaxQueueSize(places), sdklog.WithExportMaxBatchSize(atOnce),
		sdklog.WithExportInterval(toGather), sdklog.WithExportTimeout(toWait)), way}
}

type linesIn struct {
	sdklog.Processor

	way *way
}

func (l linesIn) OnEmit(ctx context.Context, line *sdklog.Record) error {
	if !l.way.hasPlace() {
		return nil
	}
	return l.Processor.OnEmit(ctx, line)
}

type linesOut struct {
	sdklog.Exporter

	way *way
}

func (l linesOut) Export(ctx context.Context, lines []sdklog.Record) error {
	l.way.sent(len(lines), l.Exporter.Export(ctx, lines))
	return nil
}
