package unisono

import (
	"context"
	"errors"
	"log/slog"
	"maps"
	"slices"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
)

const chain = "0af7651916cd43dd8448eb211c80319c"

func headers(parent string, states ...string) *connect.Header {
	header := &connect.Header{}
	header.Set(traceParent, parent)
	for _, state := range states {
		header.Add(traceState, state)
	}
	return header
}

func isSame(one, other *connect.Header) bool {
	return maps.EqualFunc(maps.Collect(one.All()), maps.Collect(other.All()), slices.Equal[[]string])
}

// Nobody here makes a step of it, so the next program has to hear of the one that came.
func TestAPlaceGoesOnAsItCame(t *testing.T) {
	t.Parallel()
	const came = "00-" + chain + "-b7ad6b7169203331-01"
	trace, is := ReadTrace(headers(came, "a=1", "b=2"))
	if !is || trace.ID != chain {
		t.Fatalf("%v", trace)
	}
	goes := headers("of-another", "c=3")
	if trace.Write(goes); !isSame(goes, headers(came, "a=1,b=2")) {
		t.Errorf("%v", goes)
	}
	if (Trace{}).Write(goes); !isSame(goes, headers(came, "a=1,b=2")) {
		t.Errorf("none has written %v", goes)
	}
	long, _ := ReadTrace(headers(came, strings.Repeat("a", longestState+1)))
	if long.Write(goes); !isSame(goes, headers(came)) {
		t.Errorf("%v", goes)
	}
}

func TestANewPlaceIsOneThatOthersCanRead(t *testing.T) {
	t.Parallel()
	fresh, goes := newTrace(), &connect.Header{}
	fresh.Write(goes)
	if read, is := ReadTrace(goes); !is || read != fresh || read == newTrace() {
		t.Errorf("%v is read as %v", fresh, read)
	}
}

func TestACallBelongsToTheStepThatBroughtItAndToTheChainThatItNames(t *testing.T) {
	t.Parallel()
	var none Trace
	place := func(id, step string) Trace { return Trace{ID: id, parent: parentOf(id, step, "01")} }
	step := place(chain, strings.Repeat("1", 16))
	same := place(chain, strings.Repeat("2", 16))
	other := place(strings.Repeat("a", 32), strings.Repeat("3", 16))
	for what, one := range map[string]struct{ step, named, to, broughtBy Trace }{
		"in none":               {none, none, none, none},
		"named":                 {none, same, same, none},
		"inside":                {step, none, step, none},
		"inside, the same":      {step, same, step, none},
		"inside, and another's": {step, other, other, step},
	} {
		ctx, call := context.Background(), &Call{Header: &connect.Header{}}
		if one.step != none {
			ctx = WithTrace(ctx, one.step)
		}
		if one.named != none {
			one.named.Write(call.Header)
		}
		if to, broughtBy := call.Belongs(ctx); to != one.to || broughtBy != one.broughtBy {
			t.Errorf("%s: %v, %v", what, to, broughtBy)
		}
	}
}

// It goes on as the version of W3C that is known here, and that one has two flags.
func TestAFlagOfALaterVersionGoesNoFurther(t *testing.T) {
	t.Parallel()
	const step = "-" + chain + "-b7ad6b7169203331-"
	for came, goes := range map[string]string{"00" + step + "ff": "03", "cc" + step + "09-more": "01", "00" + step + "02": "02", "00" + step + "a4": "00"} {
		header := &connect.Header{}
		trace, _ := ReadTrace(headers(came))
		if trace.Write(header); header.Get(traceParent) != "00"+step+goes {
			t.Errorf("%s goes on as %s", came, header.Get(traceParent))
		}
	}
}

// It stands in every line of the log, so nothing else may come in with it.
func TestWhatIsNoNumberIsNotTaken(t *testing.T) {
	t.Parallel()
	for _, wrong := range []string{
		"",
		"call-7",
		"00-" + chain + "-b7ad6b7169203331",
		"ff-" + chain + "-b7ad6b7169203331-01",
		"0-" + chain + "-b7ad6b7169203331-01",
		"00-" + strings.Repeat("0", 32) + "-b7ad6b7169203331-01",
		"00-" + chain + "-" + strings.Repeat("0", 16) + "-01",
		"00-" + chain + "-b7ad6b716920333-01",
		"00-" + chain + "-b7ad6b7169203331-1",
		"00-" + strings.Repeat("A", 32) + "-b7ad6b7169203331-01",
		"00-" + chain[1:] + "-b7ad6b7169203331-01",
	} {
		if trace, is := ReadTrace(headers(wrong)); is {
			t.Errorf("%q: %v", wrong, trace)
		}
	}
}

// The logic may have named another chain itself.
func TestACallThatNamesItsChainKeepsIt(t *testing.T) {
	t.Parallel()
	ctx, own := WithTrace(context.Background(), newTrace()), headers("00-"+chain+"-b7ad6b7169203331-01")
	header := headers(own.Get(traceParent))
	if err := (logCalls{}).Send(ctx, header); err != nil || !isSame(header, own) {
		t.Errorf("%v, %v", header, err)
	}
}

// They are those of the call and not of the group.
func TestALineInAGroupHasTheNumberOfItsCallToo(t *testing.T) {
	t.Parallel()
	ctx := context.WithValue(context.Background(), inLogKey{}, inLog{method: "/a", trace: chain})
	const of = " method=/a trace=" + chain
	for what, one := range map[string]struct {
		change   func(*slog.Logger) *slog.Logger
		says     []any
		expected string
	}{
		"no group": {func(log *slog.Logger) *slog.Logger { return log }, []any{"id", "3"}, " id=3" + of},
		"a group":  {func(log *slog.Logger) *slog.Logger { return log.WithGroup("shelf") }, []any{"id", "3"}, of + " shelf.id=3"},
		"a group in a group": {func(log *slog.Logger) *slog.Logger {
			return log.With("shop", 7).WithGroup("shelf").With("row", 2).WithGroup("book")
		}, []any{"id", "3"}, " shop=7" + of + " shelf.row=2 shelf.book.id=3"},
		"given before": {func(log *slog.Logger) *slog.Logger { return log.With("method", "mine", "trace", "none") }, nil, " method=mine trace=none"},
		"given long before": {func(log *slog.Logger) *slog.Logger {
			return log.With("method", "mine", "trace", "none").With("shop", 7)
		}, nil, " method=mine trace=none shop=7"},
		"given before both":    {func(log *slog.Logger) *slog.Logger { return log.With("method", "mine").WithGroup("shelf") }, []any{"id", "3"}, " method=mine trace=" + chain + " shelf.id=3"},
		"one in the line":      {func(log *slog.Logger) *slog.Logger { return log }, []any{"trace", "none"}, " trace=none method=/a"},
		"one of the group":     {func(log *slog.Logger) *slog.Logger { return log.WithGroup("shelf") }, []any{"method", "mine"}, of + " shelf.method=mine"},
		"given to the group":   {func(log *slog.Logger) *slog.Logger { return log.WithGroup("shelf").With("trace", "none") }, []any{"id", "3"}, of + " shelf.trace=none shelf.id=3"},
		"a group with no name": {func(log *slog.Logger) *slog.Logger { return slog.New(log.Handler().WithGroup("")) }, []any{"trace", "none"}, " trace=none method=/a"},
	} {
		var text strings.Builder
		log := one.change(slog.New(NewLogHandler(slog.NewTextHandler(&text, nil))))
		if log.InfoContext(ctx, "work", one.says...); !strings.HasSuffix(text.String(), " msg=work"+one.expected+"\n") {
			t.Errorf("%s: %s", what, text.String())
		}
	}
}

// It has no method, and says the name of the message in its place.
func TestALineOfASubscriberHasTheNumberAndTheDataOfItsWork(t *testing.T) {
	t.Parallel()
	ctx := context.WithValue(context.Background(), inLogKey{}, inLog{data: "a.Book", trace: chain})
	for expected, says := range map[string][]any{" data=a.Book trace=" + chain: nil, " data=mine trace=" + chain: {"data", "mine"}} {
		var text strings.Builder
		if slog.New(NewLogHandler(slog.NewTextHandler(&text, nil))).InfoContext(ctx, "work", says...); !strings.HasSuffix(text.String(), " msg=work"+expected+"\n") {
			t.Error(text.String())
		}
	}
}

// One is made of another, and that one stays as it is.
func TestTwoLoggersOfOneGroupKeepWhatIsTheirs(t *testing.T) {
	t.Parallel()
	var text strings.Builder
	group := slog.New(NewLogHandler(slog.NewTextHandler(&text, nil))).WithGroup("shelf").With("a", 1).With("b", 2)
	one, other := group.With("c", 3), group.With("d", 4)
	ctx := context.WithValue(context.Background(), inLogKey{}, inLog{method: "/a", trace: chain})
	for expected, log := range map[string]*slog.Logger{" shelf.a=1 shelf.b=2 shelf.c=3\n": one, " shelf.a=1 shelf.b=2 shelf.d=4\n": other} {
		text.Reset()
		if log.InfoContext(ctx, "work"); !strings.HasSuffix(text.String(), " trace="+chain+expected) {
			t.Error(text.String())
		}
	}
}

// Two handlers may get the same line, one after the other.
func TestALineIsNotChangedForOthers(t *testing.T) {
	t.Parallel()
	var text strings.Builder
	handler := NewLogHandler(slog.NewTextHandler(&text, nil))
	line := slog.NewRecord(time.Time{}, slog.LevelInfo, "work", 0)
	// One by one, so that the list has room for more.
	for number := range 10 {
		line.AddAttrs(slog.Int("a", number))
	}
	ctx := context.WithValue(context.Background(), inLogKey{}, inLog{method: "/a", trace: chain})
	if err := errors.Join(handler.Handle(ctx, line), handler.Handle(ctx, line)); err != nil {
		t.Fatal(err)
	}
	if one, other, _ := strings.Cut(text.String(), "\n"); one+"\n" != other || strings.Contains(one, "BUG") || line.NumAttrs() != 10 {
		t.Error(text.String())
	}
}

// A part can be made quieter and never louder, however it is named.
func TestAProgramMakesAPartOfItsLogQuieter(t *testing.T) {
	t.Parallel()
	var text strings.Builder
	handler := NewLogHandler(slog.NewTextHandler(&text, nil),
		AtMost("unisono/places", NoLines), AtMost("unisono", slog.LevelWarn), AtMost("queue", slog.LevelDebug), AtMost("queue", slog.LevelError))
	for _, one := range []struct {
		part  string
		level slog.Level
		taken bool
	}{
		{"unisono/places", slog.LevelError, false},
		{"unisono/serve", slog.LevelWarn, true},
		{"unisono/serve", slog.LevelInfo, false},
		{"unisono", slog.LevelInfo, false},
		{"unisonous", slog.LevelInfo, true},
		{"queue", slog.LevelDebug, false},
		{"queue", slog.LevelWarn, false},
		{"queue/channel", slog.LevelError, true},
		{"shelves", slog.LevelInfo, true},
		{"shelves", slog.LevelDebug, false},
	} {
		for how, log := range map[string]*slog.Logger{
			"in the line": slog.New(handler), "in the logger": slog.New(handler).With("part", one.part),
			"before a group": slog.New(handler).With("part", one.part).WithGroup("shelf").With("a", 1),
		} {
			text.Reset()
			if how == "in the line" {
				log.Log(t.Context(), one.level, "a line", "part", one.part)
			} else {
				log.Log(t.Context(), one.level, "a line")
			}
			if (text.Len() > 0) != one.taken {
				t.Errorf("%s, %s, %s: %q", one.part, one.level, how, text.String())
			}
		}
	}
}
