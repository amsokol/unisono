// Package contract is what the code of a contract stands on, `<package>.contract.go`, which
// protoc-gen-unisono-go writes. It is small, because whoever takes only the messages and a client of
// a contract gets it too.
package contract

import (
	"errors"
	"slices"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// A Contract is what a program takes a contract by: `UnisonoContract()` in the package of its code.
type Contract struct {
	// Files are the files of proto that it is made of.
	Files []protoreflect.FileDescriptor
	// Options are all options that it could use. Go itself knows an option only by its number, when
	// nobody has brought the code of it.
	Options []Option
	// Tools are its tools and events for an agent, as MCP describes them, in JSON.
	Tools string
}

// An Option is one of proto, such as `(unisono.mcp.v1.tool)`.
type Option struct {
	// Of is what it stands at: `google.protobuf.MethodOptions`.
	Of protoreflect.FullName
	// Number is the one that is written for it.
	Number protoreflect.FieldNumber
	// Name is what a contract calls it: `unisono.mcp.v1.tool`.
	Name protoreflect.FullName
}

// WithProblem gives an error a name in place of any that it has, and with an empty one it has none. The
// service is the one whose contract has the name. Of an error of a neighbour the code and the words
// stay, and nothing else goes out. One that is not of Connect gets the code "unknown" and no words. What
// it was before is its cause, for the log.
//
// The code of a contract calls it, with a type for the errors of each method.
func WithProblem(err error, service protoreflect.FullName, name string) *connect.Error {
	said := find(err)
	named := connect.NewError(said.Code(), said.Message()).WithCause(err)
	if said != nil && !said.IsRemote() {
		for _, one := range said.Details() {
			if !isName(one) {
				named = named.WithDetail(one)
			}
		}
	}
	if name == "" {
		return named
	}
	detail, broken := connectproto.NewErrorDetail(&errdetails.ErrorInfo{Reason: name, Domain: string(service)})
	if broken != nil {
		// It is not written in UTF-8, and no contract has such a name.
		return named
	}
	return named.WithDetail(detail)
}

// ProblemOf tells which of these names an error has, and "" when it has none of them: the neighbour is
// away, it has broken, the error is one of another service, or the neighbour is newer than this program
// and has learned another name.
//
// The code of a contract calls it, with a type for the errors of each method.
func ProblemOf[Problem ~string](err error, service protoreflect.FullName, names ...Problem) Problem {
	said := find(err)
	if said == nil {
		return ""
	}
	for _, one := range said.Details() {
		info := &errdetails.ErrorInfo{}
		if !isName(one) || proto.Unmarshal(one.Value, info) != nil {
			continue
		}
		if name := Problem(info.GetReason()); info.GetDomain() == string(service) && slices.Contains(names, name) {
			return name
		}
		return ""
	}
	return ""
}

// find gives the error of Connect in this one, or nil. A client of connect-go puts it into another one.
func find(err error) *connect.Error {
	var said *connect.Error
	if !errors.As(err, &said) {
		return nil
	}
	return said
}

// isName knows a detail that names an error. Over gRPC its type may have an address before it.
func isName(detail *connect.ErrorDetail) bool {
	return connectproto.ErrorDetailToAny(detail).MessageIs((*errdetails.ErrorInfo)(nil))
}
