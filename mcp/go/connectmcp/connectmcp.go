// Package connectmcp is MCP as one more protocol of Connect. It stands beside connecthttp, and
// Connect itself is not changed for it: the methods of a server are tools, and a client that was
// generated for Connect calls them over MCP.
package connectmcp

import (
	"context"
	"encoding/json"
	"errors"

	"connectrpc.com/connect/v2"
)

const (
	// Protocol is what connect.CallInfo names the protocol of a call that came over MCP.
	Protocol = "mcp"
	// methodKey is where the description of a tool names its method, and so does the call of a
	// program: in `_meta`. There a method is known also when it is no tool, or another one has the
	// same name.
	methodKey = "io.github.amsokol.unisono/method"
	// errorKey is where an answer has the whole error of Connect: in `_meta`.
	errorKey = "io.github.amsokol.unisono/error"
	// timeoutHeader says how long whoever calls waits, as Connect has it.
	timeoutHeader = "Connect-Timeout-Ms"
	// timeoutDigits is how many digits the number may have there.
	timeoutDigits = 10
)

// A wireError is an error as Connect writes it in JSON.
type wireError struct {
	Code    connect.Code `json:"code"`
	Message string       `json:"message,omitempty"`
	Details []wireDetail `json:"details,omitempty"`
}

type wireDetail struct {
	Type  string    `json:"type"`
	Value rawBase64 `json:"value"`
}

// told gives what whoever calls may know of an error: as with every protocol of Connect, that is
// what the method itself has said, and neither the words of a neighbour nor those of a library.
func told(err error) *connect.Error {
	var said *connect.Error
	switch {
	case !errors.As(err, &said) || said == nil:
		return connect.NewError(codeOf(err), "")
	case said.IsRemote():
		return connect.NewError(connect.CodeInternal, "")
	default:
		return said
	}
}

// codeOf knows also how the context of a call ends, as every protocol of Connect does.
func codeOf(err error) connect.Code {
	switch {
	case errors.Is(err, context.Canceled):
		return connect.CodeCanceled
	case errors.Is(err, context.DeadlineExceeded):
		return connect.CodeDeadlineExceeded
	default:
		return connect.CodeOf(err)
	}
}

func toWire(err *connect.Error) wireError {
	wire := wireError{Code: err.Code(), Message: err.Message()}
	for _, detail := range err.Details() {
		wire.Details = append(wire.Details, wireDetail{Type: detail.Type, Value: detail.Value})
	}
	return wire
}

func (w wireError) error() *connect.Error {
	err := connect.NewError(w.Code, w.Message)
	for _, detail := range w.Details {
		err = err.WithDetail(&connect.ErrorDetail{Type: detail.Type, Value: detail.Value})
	}
	return err.WithRemote()
}

// rawBase64 is written without the padding, as Connect does it, and read with it or without.
type rawBase64 []byte

func (b rawBase64) MarshalJSON() ([]byte, error) {
	return json.Marshal(connect.EncodeBinaryHeader(b))
}

func (b *rawBase64) UnmarshalJSON(data []byte) error {
	var text string
	if err := json.Unmarshal(data, &text); err != nil {
		return err
	}
	value, err := connect.DecodeBinaryHeader(text)
	*b = value
	return err
}
