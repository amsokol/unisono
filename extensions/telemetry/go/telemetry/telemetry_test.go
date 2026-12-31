package telemetry_test

import (
	"fmt"
	"log/slog"
	"math"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	traces "go.opentelemetry.io/proto/otlp/collector/trace/v1"
	"google.golang.org/protobuf/proto"

	"github.com/amsokol/unisono/extensions/telemetry/go/telemetry"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetrytest"
)

func TestWhatCannotBeUsedIsRefused(t *testing.T) {
	t.Parallel()
	settings := telemetry.Settings{Address: "http://collector.test:4318/", Name: "test", Version: "0.0.0"}
	start := func(settings telemetry.Settings, changes ...telemetry.Option) error {
		sends, err := telemetry.Start(settings, changes...)
		if err == nil {
			sends.Finish()
		}
		return err
	}
	if err := start(settings); err != nil {
		t.Error(err)
	}
	for _, wrong := range []string{
		"", "https://collector.test", "collector.test:4318", "//collector.test", "/v1/traces", "http://", "http://me:it@collector.test",
		"http://me@collector.test", "http://collector.test/?key=1", "http://collector.test/#it", "http://collector test",
	} {
		settings := settings
		settings.Address = wrong
		// It may hold a password.
		if err := start(settings); err == nil || !strings.Contains(err.Error(), "http://localhost:4318") || strings.Contains(err.Error(), "me") && strings.Contains(err.Error(), "it@") {
			t.Errorf("%q: %v", wrong, err)
		}
	}
	for share, isGood := range map[float64]bool{0: true, 1: true, -0.1: false, 1.1: false, math.NaN(): false, math.Inf(1): false} {
		err := start(settings, telemetry.WithShareOfNewChains(share))
		if (err == nil) != isGood || err != nil && err.Error() != fmt.Sprintf("the share of new chains goes from 0.0 to 1.0, and this is %v", share) {
			t.Errorf("%v: %v", share, err)
		}
	}
}

func TestOnlyNewChainsAreLeftOut(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t, telemetry.WithShareOfNewChains(0))
	address := seen.program(t) + "/" + getBook
	// It has a number all the same, for the log and for the neighbours.
	if _, said := call(t.Context(), t, address, `{"id":"a-book"}`, nil); !strings.Contains(said, `"title":"00-`) || !strings.Contains(said, `-00"`) {
		t.Error(said)
	}
	id, parent := chain(70, "01")
	call(t.Context(), t, address, `{"id":"a-book"}`, map[string]string{"Traceparent": parent})
	seen.expect(t, id, "test server "+getBook, "  test internal look at the shelf")
	if steps := seen.Steps(); len(steps) != 2 {
		t.Errorf("%+v", steps)
	}
}

// Every variable that the modules of OpenTelemetry read. None of them may change where it goes, whose it is, or how much of
// it.
func TestTheEnvironmentChangesNothing(t *testing.T) {
	for name, value := range map[string]string{
		"HTTP_PROXY": "http://127.0.0.1:9", "http_proxy": "http://127.0.0.1:9", "NO_PROXY": "", "no_proxy": "",
		"OTEL_SDK_DISABLED": "true", "OTEL_SERVICE_NAME": "of-the-environment", "OTEL_RESOURCE_ATTRIBUTES": "from=of-the-environment,service.name=of-the-environment",
		"OTEL_TRACES_SAMPLER": "always_off", "OTEL_TRACES_SAMPLER_ARG": "0",
		"OTEL_BSP_SCHEDULE_DELAY": "3600000", "OTEL_BSP_EXPORT_TIMEOUT": "1", "OTEL_BSP_MAX_QUEUE_SIZE": "1", "OTEL_BSP_MAX_EXPORT_BATCH_SIZE": "1",
		"OTEL_BLRP_SCHEDULE_DELAY": "3600000", "OTEL_BLRP_EXPORT_TIMEOUT": "1", "OTEL_BLRP_MAX_QUEUE_SIZE": "1", "OTEL_BLRP_MAX_EXPORT_BATCH_SIZE": "1",
		"OTEL_ATTRIBUTE_VALUE_LENGTH_LIMIT": "1", "OTEL_ATTRIBUTE_COUNT_LIMIT": "0", "OTEL_SPAN_ATTRIBUTE_VALUE_LENGTH_LIMIT": "1",
		"OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT": "0", "OTEL_SPAN_EVENT_COUNT_LIMIT": "0", "OTEL_SPAN_LINK_COUNT_LIMIT": "0",
		"OTEL_SPAN_ATTRIBUTE_VALUE_DEPTH_LIMIT": "0", "OTEL_EVENT_ATTRIBUTE_COUNT_LIMIT": "0", "OTEL_LINK_ATTRIBUTE_COUNT_LIMIT": "0",
		"OTEL_LOGRECORD_ATTRIBUTE_VALUE_LENGTH_LIMIT": "1", "OTEL_LOGRECORD_ATTRIBUTE_COUNT_LIMIT": "0", "OTEL_LOGRECORD_ATTRIBUTE_VALUE_DEPTH_LIMIT": "0",
		"OTEL_GO_X_OBSERVABILITY": "true", "OTEL_GO_X_RESOURCE": "true",
	} {
		t.Setenv(name, value)
	}
	for _, of := range []string{"", "TRACES_", "LOGS_"} {
		for name, value := range map[string]string{
			"ENDPOINT": "https://127.0.0.1:9", "PROTOCOL": "grpc", "TIMEOUT": "1", "COMPRESSION": "gzip", "INSECURE": "false",
			"HEADERS":     "x-key=of-the-environment,content-type=text/plain",
			"CERTIFICATE": "/no/such/file", "CLIENT_CERTIFICATE": "/no/such/file", "CLIENT_KEY": "/no/such/file",
		} {
			t.Setenv("OTEL_EXPORTER_OTLP_"+of+name, value)
		}
	}
	collector := telemetrytest.Start(t)
	seen := watchAt(t, collector, telemetry.Settings{
		// The collector stands behind a path that it takes off.
		Address: collector.Address + "/", Name: "test", Version: "1.2.3", Attributes: map[string]string{"deployment.environment.name": "of-the-test"},
	})
	ofTheAgent, inMessage := chain(71, "01")
	ofTheGateway, byHTTP := chain(72, "01")
	call(t.Context(), t, seen.program(t)+"/mcp",
		`{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"GetBook","arguments":{"id":"a-book"},"_meta":{"traceparent":"`+inMessage+`"}}}`,
		map[string]string{"Traceparent": byHTTP})
	// Nobody flushes here: it goes by itself within the second.
	seen.Collector.Until(t, func() bool { return len(seen.Steps()) > 0 && len(seen.Lines()) > 0 })
	steps, lines := seen.of(t, ofTheAgent, 2, 3)
	if method := named(t, steps, getBook); method.Attributes["rpc.method"] != getBook || len(method.Links) != 1 || method.Links[0] != ofTheGateway {
		t.Errorf("%+v", method)
	}
	if lines[0].Fields["rpc.method"] != getBook {
		t.Errorf("%+v", lines)
	}
	raw := seen.Raw()
	for _, is := range []string{"of-the-test", "deployment.environment.name", "service.version", "1.2.3", "telemetry.sdk.language"} {
		if !strings.Contains(raw, is) {
			t.Errorf("%s is not said", is)
		}
	}
	for _, isNot := range []string{"of-the-environment", "Content-Encoding"} {
		if strings.Contains(raw, isNot) {
			t.Errorf("%s is said", isNot)
		}
	}
}

// The program has named one address, and says to whoever reads it that it calls no other.
func TestAnAnswerSendsItNowhereElse(t *testing.T) { //nolint:paralleltest // See watch.
	elsewhere := telemetrytest.Start(t)
	asked := make(chan string, 10)
	sendsOn := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		asked <- request.URL.Path
		http.Redirect(writer, request, elsewhere.Address+request.URL.Path, http.StatusTemporaryRedirect)
	}))
	t.Cleanup(sendsOn.Close)
	seen := watchAt(t, elsewhere, telemetry.Settings{Address: sendsOn.URL + "/behind", Name: "test", Version: "0.0.0"})
	slog.Warn("a line")
	seen.sends.Finish()
	if path := <-asked; path != "/behind/v1/logs" || elsewhere.Asked() != 0 {
		t.Errorf("%s, and elsewhere %d", path, elsewhere.Asked())
	}
	if said := seen.log.String(); !strings.Contains(said, "they are lost until it does") || !strings.Contains(said, "the last steps and lines did not reach the collector") {
		t.Error(said)
	}
}

// Nobody has to wait for the collector, and whoever looks after the program reads that it is not there: once for each of
// the two.
func TestNobodyWaitsForACollector(t *testing.T) { //nolint:paralleltest // See watch.
	for what, one := range map[string]struct {
		behaviour telemetrytest.Behaviour
		address   string
	}{
		"not there": {address: "http://127.0.0.1:1"},
		"silent":    {behaviour: telemetrytest.Behaviour{IsSilent: true}},
		"refuses":   {behaviour: telemetrytest.Behaviour{Refuses: http.StatusServiceUnavailable}},
	} {
		t.Run(what, func(t *testing.T) {
			collector := telemetrytest.Start(t)
			collector.Behave(one.behaviour)
			address := collector.Address
			if one.address != "" {
				address = one.address
			}
			seen := watchAt(t, collector, telemetry.Settings{Address: address, Name: "test", Version: "0.0.0"})
			method := seen.program(t) + "/" + getBook
			begun := time.Now()
			for range 50 {
				call(t.Context(), t, method, `{"id":"a-book"}`, nil)
			}
			// To wait once would be 5 seconds.
			if took := time.Since(begun); took > 4*time.Second {
				t.Errorf("the calls took %s", took)
			}
			begun = time.Now()
			seen.sends.Finish()
			if took := time.Since(begun); took > 8*time.Second {
				t.Errorf("the end took %s", took)
			}
			if said := seen.log.String(); strings.Count(said, "the last steps and lines did not reach the collector of OpenTelemetry") != 1 {
				t.Errorf("%s", said)
			}
		})
	}
}

func TestWhatWasLostIsToldWhenTheCollectorIsBack(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	// After some others, such as 503, it would be sent again within the next seconds.
	seen.Behave(telemetrytest.Behaviour{Refuses: http.StatusBadRequest})
	slog.Warn("lost")
	slog.Warn("lost too")
	seen.sends.Flush()
	seen.Behave(telemetrytest.Behaviour{})
	slog.Warn("there again")
	seen.sends.Flush()
	// What the log says of the way does not go that way.
	if lines := seen.Lines(); len(lines) != 1 || lines[0].Text != "there again" {
		t.Errorf("%+v", lines)
	}
	const isLost = `part=unisono/telemetry what=lines why="`
	if said := seen.log.String(); strings.Count(said, isLost) != 1 {
		t.Error(said)
	}
	seen.Behave(telemetrytest.Behaviour{Refuses: http.StatusBadRequest})
	for range 2 {
		slog.Warn("lost once more")
		seen.sends.Flush()
	}
	said := seen.log.String()
	if strings.Count(said, isLost) != 2 {
		t.Error(said)
	}
	// It is none that the log takes here: it takes warnings alone.
	if strings.Contains(said, "takes them again") {
		t.Error(said)
	}
}

// It would not be told of otherwise that it had been away.
func TestTheCollectorTakesAgainWhatItCouldNotTakeAtOnce(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	seen.Behave(telemetrytest.Behaviour{Refuses: http.StatusServiceUnavailable})
	slog.Warn("a line")
	flushed := make(chan struct{})
	go func() {
		seen.sends.Flush()
		close(flushed)
	}()
	seen.Collector.Until(t, func() bool { return seen.Asked() > 0 })
	seen.Behave(telemetrytest.Behaviour{})
	<-flushed
	if lines := seen.Lines(); len(lines) != 1 || strings.Contains(seen.log.String(), "unisono/telemetry") {
		t.Errorf("%+v, %s", lines, seen.log)
	}
}

// A collector may say something beside, or leave out a few. It has the others, so nothing is lost and it is not away.
func TestWhatTheCollectorSaysBesideIsToldOnce(t *testing.T) { //nolint:paralleltest // See watch.
	var beside atomic.Pointer[traces.ExportTracePartialSuccess]
	collector := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, _ *http.Request) {
		answer, _ := proto.Marshal(&traces.ExportTraceServiceResponse{PartialSuccess: beside.Load()})
		writer.Header().Set("Content-Type", "application/x-protobuf")
		_, _ = writer.Write(answer)
	}))
	t.Cleanup(collector.Close)
	seen := watchAt(t, telemetrytest.Start(t), telemetry.Settings{Address: collector.URL, Name: "test", Version: "0.0.0"})
	send := func() {
		t.Helper()
		_, step := seen.sends.TracerProvider().Tracer("test").Start(t.Context(), "a step")
		step.End()
		slog.Warn("a line")
		seen.sends.Flush()
	}
	told := func(text string) {
		t.Helper()
		send()
		send()
		line := `msg="the collector of OpenTelemetry has something to say" part=unisono/telemetry what=` + text
		if said := seen.log.String(); strings.Count(said, line) != 1 {
			t.Errorf("%q is not told once:\n%s", line, said)
		}
	}
	beside.Store(&traces.ExportTracePartialSuccess{ErrorMessage: "come at night"})
	told(`steps why="traces export: OTLP partial success: come at night (0 spans rejected)"`)
	told(`lines why="OTLP partial success: come at night (0 logs rejected)"`)
	// It is told again when it had nothing to say in between.
	beside.Store(nil)
	send()
	beside.Store(&traces.ExportTracePartialSuccess{RejectedSpans: 1})
	told(`steps why="traces export: OTLP partial success: empty message (1 spans rejected)"`)
	told(`lines why="OTLP partial success: empty message (1 logs rejected)"`)
	seen.sends.Finish()
	if said := seen.log.String(); strings.Count(said, "part=unisono/telemetry") != 4 {
		t.Error(said)
	}
}

// A collector, or what stands before it, closes a connection that nobody has used for a while, perhaps just when the next
// message goes there.
func TestNothingIsLostWithAConnection(t *testing.T) { //nolint:paralleltest // See watch.
	var (
		known sync.Map
		taken atomic.Int64
	)
	collector := httptest.NewServer(http.HandlerFunc(func(writer http.ResponseWriter, request *http.Request) {
		if _, isKnown := known.LoadOrStore(request.RemoteAddr, true); !isKnown {
			taken.Add(1)
			return
		}
		if connection, _, err := http.NewResponseController(writer).Hijack(); err == nil {
			_ = connection.Close()
		}
	}))
	t.Cleanup(collector.Close)
	seen := watchAt(t, telemetrytest.Start(t), telemetry.Settings{Address: collector.URL, Name: "test", Version: "0.0.0"})
	for range 5 {
		slog.Warn("a line")
		seen.sends.Flush()
	}
	if said := seen.log.String(); taken.Load() != 5 || strings.Contains(said, "unisono/telemetry") {
		t.Errorf("%d are taken:\n%s", taken.Load(), said)
	}
}
