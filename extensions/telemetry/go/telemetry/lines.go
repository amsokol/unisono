package telemetry

import (
	"context"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"go.opentelemetry.io/contrib/bridges/otelslog"
	"go.opentelemetry.io/otel/attribute"
	sdklog "go.opentelemetry.io/otel/sdk/log"
)

// lineHandler gives lines to the collector: those that the log takes.
type lineHandler struct {
	slog.Handler

	log slog.Handler
}

func newLineHandler(lines *sdklog.LoggerProvider, log slog.Handler) slog.Handler {
	return lineHandler{otelslog.NewHandler(scope, otelslog.WithLoggerProvider(lines)), log}
}

func (l lineHandler) Enabled(ctx context.Context, level slog.Level) bool {
	return l.log.Enabled(ctx, level)
}

func (l lineHandler) Handle(ctx context.Context, line slog.Record) error {
	if ctx.Value(ofTheWay{}) != nil {
		return nil
	}
	changed := slog.NewRecord(line.Time, line.Level, line.Message, line.PC)
	line.Attrs(func(one slog.Attr) bool { changed.AddAttrs(withText(one)); return true })
	return l.Handler.Handle(ctx, changed)
}

func (l lineHandler) WithAttrs(said []slog.Attr) slog.Handler {
	return lineHandler{l.Handler.WithAttrs(withTexts(said)), l.log.WithAttrs(said)}
}

func (l lineHandler) WithGroup(name string) slog.Handler {
	return lineHandler{l.Handler.WithGroup(name), l.log.WithGroup(name)}
}

// withText says of a value what the log says of it. By itself the bridge would look into it, and find what its type keeps
// out of a log, such as a secret; and an error would be the one of the whole line, with what the program calls it lost.
func withText(one slog.Attr) slog.Attr {
	one.Value = one.Value.Resolve()
	switch one.Value.Kind() {
	case slog.KindGroup:
		one.Value = slog.GroupValue(withTexts(one.Value.Group())...)
	case slog.KindAny, slog.KindDuration, slog.KindTime:
		one.Value = slog.StringValue(textOf(one.Value))
	case slog.KindBool, slog.KindFloat64, slog.KindInt64, slog.KindUint64, slog.KindString, slog.KindLogValuer:
		// They hide nothing, and the last has just said what it is.
	}
	return one
}

// textOf has it from the log itself, which also knows what to say of a value that breaks when it is asked.
func textOf(value slog.Value) string {
	const name = "value"
	var written strings.Builder
	line := slog.NewRecord(time.Time{}, 0, "", 0)
	line.AddAttrs(slog.Attr{Key: name, Value: value})
	// Nothing keeps a Builder from taking it.
	_ = slog.NewTextHandler(&written, &slog.HandlerOptions{ReplaceAttr: func(_ []string, one slog.Attr) slog.Attr {
		if one.Key != name {
			return slog.Attr{}
		}
		return one
	}}).Handle(context.Background(), line)
	text := strings.TrimSuffix(strings.TrimPrefix(written.String(), name+"="), "\n")
	if strings.HasPrefix(text, `"`) {
		if whole, err := strconv.Unquote(text); err == nil {
			return whole
		}
	}
	return text
}

func withTexts(said []slog.Attr) []slog.Attr {
	texts := make([]slog.Attr, 0, len(said))
	for _, one := range said {
		texts = append(texts, withText(one))
	}
	return texts
}

type nameKey struct{}

// names says in each line of which call it is, or of which message, also to whoever reads the line alone, by the name that OpenTelemetry has
// for it.
type names struct{}

func (names) OnEmit(ctx context.Context, line *sdklog.Record) error {
	name, has := ctx.Value(nameKey{}).(attribute.KeyValue)
	if !has {
		return nil
	}
	// The log itself says both in its own words: see NewLogHandler of unisono.
	said, path, number := make([]attribute.KeyValue, 0, line.AttributesLen()+1), name.Value.String(), line.TraceID().String()
	line.WalkAttributes(func(one attribute.KeyValue) bool {
		switch text := one.Value.String(); {
		case (one.Key == "method" || one.Key == "data") && (text == path || text == "/"+path):
		case one.Key == "trace" && text == number:
		default:
			said = append(said, one)
		}
		return true
	})
	line.SetAttributes(append(said, name)...)
	return nil
}

func (names) Enabled(context.Context, sdklog.EnabledParameters) bool { return true }

func (names) Shutdown(context.Context) error { return nil }

func (names) ForceFlush(context.Context) error { return nil }
