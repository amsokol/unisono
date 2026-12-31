// Package telemetrytest is a collector of OpenTelemetry made up for tests. It keeps what it gets, and can behave as badly
// as a real one.
package telemetrytest

import (
	"encoding/hex"
	"fmt"
	"io"
	"maps"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	logs "go.opentelemetry.io/proto/otlp/collector/logs/v1"
	traces "go.opentelemetry.io/proto/otlp/collector/trace/v1"
	common "go.opentelemetry.io/proto/otlp/common/v1"
	resource "go.opentelemetry.io/proto/otlp/resource/v1"
	trace "go.opentelemetry.io/proto/otlp/trace/v1"
	"google.golang.org/protobuf/proto"
)

// A Step is one of a chain, as it came.
type Step struct {
	// Program is the name of the program, `service.name`.
	Program string
	// Chain is the number of the chain, and ID that of the step.
	Chain, ID string
	// Parent is the number of the step in which it was made. It is empty when the chain begins here.
	Parent string
	// Links are the numbers of other chains that it has to do with.
	Links []string
	// Name is what it does.
	Name string
	// Kind is `server`, `client`, `internal`, `producer` or `consumer`.
	Kind string
	// Attributes are what else is said of it.
	Attributes map[string]string
	// HasFailed tells whether it counts as an error.
	HasFailed bool
	// Why is what the step says of its error in words.
	Why string
	// Took is how long it took.
	Took time.Duration

	begun uint64
}

// A Line is one of the log, as it came.
type Line struct {
	// Program is the name of the program, `service.name`.
	Program string
	// Chain is the number of the chain, and Step that of the step in which it was written. They are empty when the line
	// belongs to none.
	Chain, Step string
	// Level is such as `INFO`.
	Level string
	// Text is what it says.
	Text string
	// Fields are what else stands in it.
	Fields map[string]string
}

// A Behaviour is how the collector answers. The zero one takes what it gets.
type Behaviour struct {
	// Refuses is the status with which it answers and takes nothing.
	Refuses int
	// IsSilent makes it take nothing and never answer.
	IsSilent bool
	// After is how long it waits before it answers.
	After time.Duration
}

// A Collector takes what programs send.
type Collector struct {
	// Address is where it is, as a program gets it.
	Address string

	t    testing.TB
	ends chan struct{}

	mu        sync.Mutex
	behaviour Behaviour
	steps     []Step
	lines     []Line
	raw       []string
	asked     int
}

// Start starts a collector at an address of its own. It ends with the test.
func Start(t testing.TB) *Collector {
	t.Helper()
	collector := &Collector{t: t, ends: make(chan struct{})}
	server := httptest.NewServer(http.HandlerFunc(collector.take))
	collector.Address = server.URL
	t.Cleanup(func() {
		close(collector.ends)
		server.Close()
	})
	return collector
}

// Behave makes it behave like this from now on.
func (c *Collector) Behave(behaviour Behaviour) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.behaviour = behaviour
}

// Steps are those that it has taken.
func (c *Collector) Steps() []Step {
	c.mu.Lock()
	defer c.mu.Unlock()
	return slices.Clone(c.steps)
}

// Lines are those of the log that it has taken.
func (c *Collector) Lines() []Line {
	c.mu.Lock()
	defer c.mu.Unlock()
	return slices.Clone(c.lines)
}

// Raw is everything that it was sent, with the headers, for whoever looks for what must not be there.
func (c *Collector) Raw() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return strings.Join(c.raw, "\n")
}

// Asked tells how often it was sent something, taken or not.
func (c *Collector) Asked() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.asked
}

// Chain gives the steps of a chain in the order in which they began, each beneath the one in which it was made and two
// places further in, such as `library client library.books.v1.CopiesService/TakeCopy not_found!`. The mark says that it
// counts as an error. The parent of the first may be one that nobody here has sent.
func (c *Collector) Chain(number string) []string {
	steps := slices.DeleteFunc(c.Steps(), func(step Step) bool { return step.Chain != number })
	slices.SortStableFunc(steps, func(one, other Step) int { return int(int64(one.begun) - int64(other.begun)) }) //nolint:gosec // They are times.
	var told []string
	for _, step := range steps {
		if !slices.ContainsFunc(steps, func(one Step) bool { return one.ID == step.Parent }) {
			told = tell(told, step, steps, "")
		}
	}
	return told
}

func tell(told []string, step Step, all []Step, into string) []string {
	text := into + step.Program + " " + step.Kind + " " + step.Name
	if code, has := step.Attributes["rpc.status_code"]; has {
		text += " " + code
	}
	if step.HasFailed {
		text += "!"
	}
	told = append(told, text)
	for _, one := range all {
		if one.Parent == step.ID {
			told = tell(told, one, all, into+"  ")
		}
	}
	return told
}

// Until waits until something is so, for at most 10 seconds, and then the test fails. What a program sends takes a second.
func (c *Collector) Until(t testing.TB, isSo func() bool) {
	t.Helper()
	for end := time.Now().Add(10 * time.Second); !isSo(); time.Sleep(20 * time.Millisecond) {
		if time.Now().After(end) {
			t.Fatalf("the collector never got it, but\n%+v\nand\n%+v", c.Steps(), c.Lines())
		}
	}
}

func (c *Collector) take(writer http.ResponseWriter, request *http.Request) {
	message, err := io.ReadAll(request.Body)
	if err != nil {
		// Whoever sent it is gone.
		return
	}
	c.mu.Lock()
	c.asked++
	c.raw = append(c.raw, fmt.Sprintf("%s %v", request.URL, request.Header), strings.ToValidUTF8(string(message), "\uFFFD"))
	behaviour := c.behaviour
	c.mu.Unlock()
	switch {
	case behaviour.IsSilent:
		c.wait(request, nil)
		return
	case behaviour.Refuses != 0:
		writer.WriteHeader(behaviour.Refuses)
		return
	case behaviour.After > 0:
		c.wait(request, time.After(behaviour.After))
	}
	writer.WriteHeader(c.keep(request, message))
}

func (c *Collector) wait(request *http.Request, end <-chan time.Time) {
	select {
	case <-end:
	case <-request.Context().Done():
	case <-c.ends:
	}
}

// keep takes a message and gives the status of the answer.
func (c *Collector) keep(request *http.Request, message []byte) int {
	// A real one reads nothing else, and looks at this alone.
	if request.Header.Get("Content-Type") != "application/x-protobuf" {
		return http.StatusUnsupportedMediaType
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	switch request.URL.Path {
	case "/v1/traces":
		sent := &traces.ExportTraceServiceRequest{}
		if err := proto.Unmarshal(message, sent); err != nil {
			return http.StatusBadRequest
		}
		c.steps = append(c.steps, c.stepsOf(sent)...)
	case "/v1/logs":
		sent := &logs.ExportLogsServiceRequest{}
		if err := proto.Unmarshal(message, sent); err != nil {
			return http.StatusBadRequest
		}
		c.lines = append(c.lines, c.linesOf(sent)...)
	default:
		return http.StatusNotFound
	}
	return http.StatusOK
}

func (c *Collector) stepsOf(sent *traces.ExportTraceServiceRequest) []Step {
	var steps []Step
	for _, ofOne := range sent.GetResourceSpans() {
		program := c.program(ofOne.GetResource())
		for _, part := range ofOne.GetScopeSpans() {
			for _, step := range part.GetSpans() {
				var links []string
				for _, link := range step.GetLinks() {
					links = append(links, hex.EncodeToString(link.GetTraceId()))
				}
				steps = append(steps, Step{
					Program: program, Chain: hex.EncodeToString(step.GetTraceId()), ID: hex.EncodeToString(step.GetSpanId()),
					Parent: hex.EncodeToString(step.GetParentSpanId()), Links: links, Name: step.GetName(),
					Kind:       strings.ToLower(strings.TrimPrefix(step.GetKind().String(), "SPAN_KIND_")),
					Attributes: c.said(step.GetAttributes()),
					HasFailed:  step.GetStatus().GetCode() == trace.Status_STATUS_CODE_ERROR, Why: step.GetStatus().GetMessage(),
					Took:  time.Duration(step.GetEndTimeUnixNano() - step.GetStartTimeUnixNano()), //nolint:gosec // It is no year.
					begun: step.GetStartTimeUnixNano(),
				})
			}
		}
	}
	return steps
}

func (c *Collector) linesOf(sent *logs.ExportLogsServiceRequest) []Line {
	var lines []Line
	for _, ofOne := range sent.GetResourceLogs() {
		program := c.program(ofOne.GetResource())
		for _, part := range ofOne.GetScopeLogs() {
			for _, line := range part.GetLogRecords() {
				lines = append(lines, Line{
					Program: program, Chain: hex.EncodeToString(line.GetTraceId()), Step: hex.EncodeToString(line.GetSpanId()),
					Level: line.GetSeverityText(), Text: text(line.GetBody()), Fields: c.said(line.GetAttributes()),
				})
			}
		}
	}
	return lines
}

func (c *Collector) program(said *resource.Resource) string {
	return c.said(said.GetAttributes())["service.name"]
}

func (c *Collector) said(attributes []*common.KeyValue) map[string]string {
	said := make(map[string]string, len(attributes))
	for _, one := range attributes {
		if _, isThere := said[one.GetKey()]; isThere {
			// OTLP forbids it, and each collector makes something else of it.
			c.t.Errorf("%s is there twice", one.GetKey())
		}
		said[one.GetKey()] = text(one.GetValue())
	}
	return said
}

func text(value *common.AnyValue) string {
	switch value := value.GetValue().(type) {
	case nil:
		return ""
	case *common.AnyValue_StringValue:
		return value.StringValue
	case *common.AnyValue_BoolValue:
		return strconv.FormatBool(value.BoolValue)
	case *common.AnyValue_IntValue:
		return strconv.FormatInt(value.IntValue, 10)
	case *common.AnyValue_DoubleValue:
		return strconv.FormatFloat(value.DoubleValue, 'g', -1, 64)
	case *common.AnyValue_BytesValue:
		return hex.EncodeToString(value.BytesValue)
	case *common.AnyValue_ArrayValue:
		var those []string
		for _, one := range value.ArrayValue.GetValues() {
			those = append(those, text(one))
		}
		return "[" + strings.Join(those, " ") + "]"
	case *common.AnyValue_KvlistValue:
		those := map[string]string{}
		for _, one := range value.KvlistValue.GetValues() {
			those[one.GetKey()] = text(one.GetValue())
		}
		var said []string
		for _, name := range slices.Sorted(maps.Keys(those)) {
			said = append(said, name+"="+those[name])
		}
		return "{" + strings.Join(said, " ") + "}"
	default:
		return fmt.Sprintf("%v", value)
	}
}
