package unisono

import (
	"bytes"
	"context"
	"errors"
	"io"
	"math"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/library/go/unisono/internal/weight"
	"github.com/amsokol/unisono/mcp/go/connectmcp"
)

var errTooLarge = connect.NewError(connect.CodeResourceExhausted, "The message is too large.")

// sized gives this one back when it is what has become of an error. To connect-go whatever a codec says is a message
// that cannot be read.
func sized(err error) error {
	if errors.Is(err, errTooLarge) {
		return errTooLarge
	}
	return err
}

// light is a message that takes little in the memory, whatever is in it.
const light = 16 << 10

// parts is how many bytes the parts of a message may take in the memory. An empty one has two bytes on its way, and as
// many as any other in the memory.
func (b bounds) parts() int { return max(32<<20, times(8, b.message)) }

func times(times, bytes int) int {
	if bytes > math.MaxInt/times {
		return math.MaxInt
	}
	return times * bytes
}

// largest lets connect-go refuse a message before all of it is there. To it zero means any size, so what is no longer
// than one byte the codecs refuse.
func (b bounds) largest() connecthttp.Option { return connecthttp.WithReadMaxBytes(max(b.message, 1)) }

// fromOneKiB compresses no answer that is shorter: it would hardly get smaller, and a very short one longer.
func fromOneKiB() connecthttp.Option { return connecthttp.WithCompressMinBytes(1 << 10) }

// onItsWay is a message with what gRPC writes before it.
func (b bounds) onItsWay() int {
	const prefix = 5
	return min(b.message, math.MaxInt-prefix) + prefix
}

// answerOverMCP has the message twice, and once in quotation marks.
func (b bounds) answerOverMCP() int { return times(4, b.message) }

// codecs are those of connect-go, and each looks at what a message will take before it reads it.
func (b bounds) codecs() connecthttp.Option {
	return connecthttp.WithCodecs(
		weighing{connectproto.NewBinaryCodec(), b, weight.ProtoExceeds},
		weighing{connectmcp.JSONCodec(), b, weight.JSONExceeds},
	)
}

type weighing struct {
	connect.Codec

	bounds  bounds
	exceeds func(data []byte, of protoreflect.MessageDescriptor, most int) bool
}

func (w weighing) UnmarshalRead(ctx context.Context, from io.Reader, message any) error {
	// connect-go gives one, and then nothing is copied.
	whole, isWhole := from.(*bytes.Buffer)
	if !isWhole {
		whole = &bytes.Buffer{}
		if _, err := whole.ReadFrom(from); err != nil {
			return err
		}
	}
	if into, isMessage := message.(proto.Message); isMessage {
		data, of := whole.Bytes(), into.ProtoReflect().Descriptor()
		if len(data) > w.bounds.message || len(data) > light && w.exceeds(data, of, w.bounds.parts()) {
			return errTooLarge
		}
	}
	return w.Codec.UnmarshalRead(ctx, whole, message)
}

// hold refuses a message that has been read already, or never was: one of MCP, or of a neighbour in the same program.
// Else the same call would break as soon as the neighbour lives elsewhere.
func (b bounds) hold(message proto.Message) error {
	size := proto.Size(message)
	if size > b.message {
		return errTooLarge
	}
	if size <= light {
		return nil
	}
	data, err := proto.Marshal(message)
	if err != nil {
		return err
	}
	return b.holds(data, message)
}

// holds refuses it by what it is when it is packed.
func (b bounds) holds(data []byte, message proto.Message) error {
	if len(data) > b.message || len(data) > light && weight.ProtoExceeds(data, message.ProtoReflect().Descriptor(), b.parts()) {
		return errTooLarge
	}
	return nil
}
