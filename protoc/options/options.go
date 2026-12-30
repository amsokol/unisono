// Package options reads what the options of the framework say.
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
	// GoesOnIn is the number of (unisono.mcp.v1.goes_on_in).
	GoesOnIn protowire.Number = 50131
	// GoesOn is the number of (unisono.mcp.v1.goes_on), which stands at a value of an enum.
	GoesOn protowire.Number = 50132
	// Event is the number of (unisono.mcp.v1.event).
	Event protowire.Number = 50133
)

// The values of Callers.
const (
	// Anyone is CALLERS_ANYONE.
	Anyone = 1
	// SignedIn is CALLERS_SIGNED_IN: the method lets no stranger in.
	SignedIn = 2
)

// Poll is DELIVERY_POLL: an agent asks what is new.
const Poll = 1

// Number gives the value of an option that is a bool or an enum, and 0 when it is not said.
func Number(of protoreflect.Descriptor, option protowire.Number) uint64 {
	var last uint64
	for value := range said(of, option, protowire.VarintType) {
		last, _ = protowire.ConsumeVarint(value)
	}
	return last
}

// Text gives the value of an option that is a string, and an empty one when it is not said.
func Text(of protoreflect.Descriptor, option protowire.Number) string {
	all := Texts(of, option)
	if len(all) == 0 {
		return ""
	}
	return all[len(all)-1]
}

// Texts gives the values of an option that is a list of strings.
func Texts(of protoreflect.Descriptor, option protowire.Number) []string {
	var all []string
	for value := range said(of, option, protowire.BytesType) {
		text, _ := protowire.ConsumeString(value)
		all = append(all, text)
	}
	return all
}

// Told is a unisono.mcp.v1.Event: what a method says with Event.
type Told struct {
	Name string
	// Each way as its number.
	Delivery []uint64
}

// EventOf gives the event that a method tells, and nil when it tells none.
func EventOf(method protoreflect.MethodDescriptor) *Told {
	var written []byte
	isSaid := false
	// Each part of it may be said by itself. One behind the other they are the whole message.
	for value := range said(method, Event, protowire.BytesType) {
		part, _ := protowire.ConsumeBytes(value)
		written, isSaid = append(written, part...), true
	}
	if !isSaid {
		return nil
	}
	const name, delivery protowire.Number = 1, 2
	event := &Told{}
	for value := range fields(written, name, protowire.BytesType) {
		event.Name, _ = protowire.ConsumeString(value)
	}
	for value := range fields(written, delivery, protowire.VarintType) {
		way, _ := protowire.ConsumeVarint(value)
		event.Delivery = append(event.Delivery, way)
	}
	// A list of numbers stands in one field, too.
	for value := range fields(written, delivery, protowire.BytesType) {
		for list, _ := protowire.ConsumeBytes(value); len(list) > 0; {
			way, length := protowire.ConsumeVarint(list)
			if length < 0 {
				break
			}
			event.Delivery, list = append(event.Delivery, way), list[length:]
		}
	}
	return event
}

// said gives each value that a method, or whatever else has options, says for one of them.
//
// There is no code in Go for the options, so what is said stands among the fields that are not known.
func said(of protoreflect.Descriptor, option protowire.Number, kind protowire.Type) iter.Seq[[]byte] {
	return fields(of.Options().ProtoReflect().GetUnknown(), option, kind)
}

// fields gives each value that a written message has for one field.
func fields(written []byte, field protowire.Number, kind protowire.Type) iter.Seq[[]byte] {
	return func(yield func([]byte) bool) {
		for left := written; len(left) > 0; {
			number, is, length := protowire.ConsumeField(left)
			if length < 0 {
				return
			}
			_, _, tag := protowire.ConsumeTag(left)
			if number == field && is == kind && !yield(left[tag:length]) {
				return
			}
			left = left[length:]
		}
	}
}
