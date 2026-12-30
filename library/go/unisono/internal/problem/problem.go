// Package problem reads the name of an error, where Connect has it: in a detail.
package problem

import (
	"errors"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/protobuf/proto"
)

// Find gives the error of Connect in this one, or nil. A client of connect-go puts it into another one.
func Find(err error) *connect.Error {
	var said *connect.Error
	if !errors.As(err, &said) {
		return nil
	}
	return said
}

// Is knows a detail that names an error. Over gRPC its type may have an address before it.
func Is(detail *connect.ErrorDetail) bool {
	return connectproto.ErrorDetailToAny(detail).MessageIs((*errdetails.ErrorInfo)(nil))
}

// Info gives the name of an error and whose it is, with its place among the details, and nil when it
// has none.
func Info(said *connect.Error) (int, *errdetails.ErrorInfo) {
	if said == nil {
		return 0, nil
	}
	for place, detail := range said.Details() {
		info := &errdetails.ErrorInfo{}
		if Is(detail) && proto.Unmarshal(detail.Value, info) == nil {
			return place, info
		}
	}
	return 0, nil
}
