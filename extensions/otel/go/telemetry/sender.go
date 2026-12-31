package telemetry

import (
	"bytes"
	"io"
	"net/http"
	"time"

	common "go.opentelemetry.io/proto/otlp/common/v1"
	resources "go.opentelemetry.io/proto/otlp/resource/v1"

	"go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracehttp"
	"go.opentelemetry.io/otel/sdk/resource"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
)

// again is how something is sent once more that the collector could not take just now.
var again = otlptracehttp.RetryConfig{Enabled: true, InitialInterval: 500 * time.Millisecond, MaxInterval: 2 * time.Second, MaxElapsedTime: toWait}

// newSender gives what brings a message to the collector. It goes to the address that the program has named, and nowhere
// else: not by a proxy that a variable of the environment names, and not where an answer sends it.
func newSender(program *resource.Resource) (*http.Client, error) {
	said := &resources.Resource{}
	for _, one := range program.Attributes() {
		said.Attributes = append(said.Attributes, &common.KeyValue{
			Key: string(one.Key), Value: &common.AnyValue{Value: &common.AnyValue_StringValue{StringValue: one.Value.String()}},
		})
	}
	packed, err := proto.Marshal(said)
	if err != nil {
		return nil, err
	}
	return &http.Client{
		// A connection that waits for the next message may be closed from there just when that one goes, and then it is lost.
		Transport:     inTheNameOf{&http.Transport{DisableKeepAlives: true}, packed},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}, nil
}

// inTheNameOf says of which program a message is. The SDK does it too, and adds whatever OTEL_RESOURCE_ATTRIBUTES says,
// with no way to keep that out.
type inTheNameOf struct {
	http.RoundTripper

	program []byte
}

func (i inTheNameOf) RoundTrip(request *http.Request) (*http.Response, error) {
	message, err := io.ReadAll(request.Body)
	_ = request.Body.Close()
	if err != nil {
		return nil, err
	}
	// Steps and lines come in the same form: each part of a message has its program as the first field.
	message, err = first(message, func(part []byte) ([]byte, error) {
		return first(part, func([]byte) ([]byte, error) { return i.program, nil })
	})
	if err != nil {
		return nil, err
	}
	sent := request.Clone(request.Context())
	sent.Body, sent.ContentLength, sent.GetBody = io.NopCloser(bytes.NewReader(message)), int64(len(message)), nil
	return i.RoundTripper.RoundTrip(sent)
}

// first changes what stands in the fields with the number 1 of a message, and leaves the others as they are.
func first(message []byte, change func([]byte) ([]byte, error)) ([]byte, error) {
	changed := make([]byte, 0, len(message))
	for len(message) > 0 {
		number, _, length := protowire.ConsumeField(message)
		if length < 0 {
			return nil, protowire.ParseError(length)
		}
		field := message[:length]
		message = message[length:]
		if number != 1 {
			changed = append(changed, field...)
			continue
		}
		_, _, tag := protowire.ConsumeTag(field)
		value, _ := protowire.ConsumeBytes(field[tag:])
		value, err := change(value)
		if err != nil {
			return nil, err
		}
		changed = protowire.AppendBytes(append(changed, field[:tag]...), value)
	}
	return changed, nil
}
