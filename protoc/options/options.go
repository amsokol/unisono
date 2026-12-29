// Package options reads what the options of the framework say of a method.
package options

import (
	"iter"

	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/reflect/protoreflect"
)

const (
	// Callers is the number of (unisono.signin.v1.callers).
	Callers protowire.Number = 50110
	// Problems is the number of (unisono.problem.v1.problems).
	Problems protowire.Number = 50120
	// Tool is the number of (unisono.mcp.v1.tool).
	Tool protowire.Number = 50130
)

// The values of Callers.
const (
	// Anyone is CALLERS_ANYONE.
	Anyone = 1
	// SignedIn is CALLERS_SIGNED_IN: the method lets no stranger in.
	SignedIn = 2
)

// Number gives the value of an option that is a bool or an enum, and 0 when the method does not say
// it.
func Number(method protoreflect.MethodDescriptor, option protowire.Number) uint64 {
	var last uint64
	for value := range said(method, option, protowire.VarintType) {
		last, _ = protowire.ConsumeVarint(value)
	}
	return last
}

// Texts gives the values of an option that is a list of strings.
func Texts(method protoreflect.MethodDescriptor, option protowire.Number) []string {
	var all []string
	for value := range said(method, option, protowire.BytesType) {
		text, _ := protowire.ConsumeString(value)
		all = append(all, text)
	}
	return all
}

// said gives each value that a method has for an option.
//
// There is no code in Go for the options, so what a method says stands among the fields that are
// not known.
func said(method protoreflect.MethodDescriptor, option protowire.Number, kind protowire.Type) iter.Seq[[]byte] {
	return func(yield func([]byte) bool) {
		unknown := method.Options().ProtoReflect().GetUnknown()
		for len(unknown) > 0 {
			number, of, length := protowire.ConsumeField(unknown)
			if length < 0 {
				return
			}
			_, _, tag := protowire.ConsumeTag(unknown)
			if number == option && of == kind && !yield(unknown[tag:length]) {
				return
			}
			unknown = unknown[length:]
		}
	}
}
