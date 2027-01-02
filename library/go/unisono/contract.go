package unisono

import (
	"encoding/json"
	"errors"
	"fmt"
	"iter"
	"maps"
	"slices"
	"strings"
	"sync/atomic"

	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/encoding/protowire"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
	"google.golang.org/protobuf/types/descriptorpb"
	"google.golang.org/protobuf/types/dynamicpb"

	mcpv1 "github.com/amsokol/unisono/library/go/generated/unisono/mcp/v1"
	problemv1 "github.com/amsokol/unisono/library/go/generated/unisono/problem/v1"
	"github.com/amsokol/unisono/library/go/unisono/contract"
)

// A Contract is what a program takes a contract by: `UnisonoContract()` in the package of its code.
type Contract = contract.Contract

// A Method is one of a contract.
type Method struct {
	// Path is `/library.books.v1.BooksService/GetBook`.
	Path    string
	service protoreflect.FullName
	options *descriptorpb.MethodOptions
	input   protoreflect.MessageType
	output  protoreflect.MessageType
	streams bool
	// here is the same of every copy.
	here *atomic.Bool
}

// Options are what the contract says of it: `proto.GetExtension(method.Options(), authv1.E_Callers)`.
// Nobody may change them.
func (m *Method) Options() *descriptorpb.MethodOptions { return m.options }

// Input describes what the method takes, for an extension whose option names a field of it.
func (m *Method) Input() protoreflect.MessageDescriptor { return m.input.Descriptor() }

// Streams tells whether the method answers with a stream of messages, for an extension that cannot stand around one.
func (m *Method) Streams() bool { return m.streams }

// IsHere tells whether a component of this program answers it. The program knows the contracts of its neighbours elsewhere
// too. The components come after [Extension.Check], so ask when there is a call.
func (m *Method) IsHere() bool { return m.here.Load() }

// methods are those of all contracts of a program, by their paths.
type methods map[string]*Method

// services gives the full name of each service, once.
func (m methods) services() iter.Seq[protoreflect.FullName] {
	names := map[protoreflect.FullName]bool{}
	for _, method := range m {
		names[method.service] = true
	}
	return maps.Keys(names)
}

// The options that the framework carries out itself: the errors of a method, which methods are tools of
// MCP, which of them only begin a work that goes on, and which methods tell events of MCP.
var own = []protoreflect.ExtensionType{
	problemv1.E_Problems, mcpv1.E_Tool, mcpv1.E_GoesOnIn, mcpv1.E_GoesOn, mcpv1.E_Event,
}

// read reads the contracts. Every option that they name has to be one that somebody carries out, and every
// rule one that can be applied.
func read(contracts []Contract, extensions []Extension) (methods, error) {
	carriedOut := &protoregistry.Types{}
	options := slices.Clone(own)
	for _, extension := range extensions {
		options = append(options, extension.Options()...)
	}
	for _, option := range options {
		// Two extensions may carry out the same one.
		if _, err := carriedOut.FindExtensionByName(option.TypeDescriptor().FullName()); err == nil {
			continue
		}
		if err := carriedOut.RegisterExtension(option); err != nil {
			return nil, fmt.Errorf("two options cannot be told apart: %w", err)
		}
	}
	known := methods{}
	for _, contract := range contracts {
		reader := &reader{contract: contract, carriedOut: carriedOut, seen: map[protoreflect.FullName]bool{}}
		found, err := reader.methods()
		if err != nil {
			return nil, err
		}
		if err := describes(contract.Tools, found); err != nil {
			return nil, err
		}
		for _, method := range found {
			for _, extension := range extensions {
				if err := extension.Check(method); err != nil {
					return nil, fmt.Errorf("%s: %w", method.Path, err)
				}
			}
			known[method.Path] = method
		}
	}
	return known, nil
}

func unreadable(why string, about ...any) error {
	return fmt.Errorf("a contract cannot be read: "+why, about...)
}

// describes refuses a description of the tools and the events that is not the one of these methods. It is
// written into the code of a contract, but a program may put a contract together itself.
func describes(tools string, found []*Method) error {
	type described []struct {
		Meta struct {
			Method string `json:"io.github.amsokol.unisono/method"`
		} `json:"_meta"`
	}
	var description struct{ Tools, Events described }
	if err := json.Unmarshal([]byte(tools), &description); err != nil {
		return unreadable("its tools: %w", err)
	}
	isTool := func(method *Method) bool { return proto.GetExtension(method.options, mcpv1.E_Tool) == true }
	isEvent := func(method *Method) bool { return proto.HasExtension(method.options, mcpv1.E_Event) }
	for _, one := range []struct {
		what      string
		described described
		isMarked  func(*Method) bool
	}{{"tools", description.Tools, isTool}, {"events", description.Events, isEvent}} {
		marked, named := map[string]bool{}, map[string]bool{}
		for _, method := range found {
			marked[method.Path] = one.isMarked(method)
		}
		for _, entry := range one.described {
			named[entry.Meta.Method] = true
		}
		// One that names no method at all is refused by what answers MCP.
		delete(named, "")
		var different []string
		for path := range marked {
			if marked[path] != named[path] {
				different = append(different, path)
			}
		}
		for path := range named {
			if _, known := marked[path]; !known {
				different = append(different, path)
			}
		}
		if len(different) > 0 {
			return unreadable("its %s are not the methods that it marks: %s", one.what, slices.Min(different))
		}
	}
	return nil
}

// A reader goes everywhere where a call of a method leads.
type reader struct {
	contract Contract
	// The options that somebody carries out, with what reads them.
	carriedOut *protoregistry.Types
	// What has been looked at.
	seen map[protoreflect.FullName]bool
}

// methods gives those of the contract, in their order.
func (r *reader) methods() ([]*Method, error) {
	var found []*Method
	for _, file := range r.contract.Files {
		if err := r.at(file.Path(), file); err != nil {
			return nil, err
		}
		for service := range each(file.Services()) {
			if err := r.at(string(service.FullName()), service); err != nil {
				return nil, err
			}
			for described := range each(service.Methods()) {
				method, err := r.method(described)
				if err != nil {
					return nil, err
				}
				found = append(found, method)
			}
		}
	}
	return found, nil
}

func (r *reader) method(described protoreflect.MethodDescriptor) (*Method, error) {
	service := described.Parent().FullName()
	method := &Method{Path: fmt.Sprintf("/%s/%s", service, described.Name()), service: service, here: &atomic.Bool{}}
	method.input, method.output = typeOf(described.Input()), typeOf(described.Output())
	method.streams = described.IsStreamingServer()
	if err := r.at(method.Path, described); err != nil {
		return nil, err
	}
	for _, message := range []protoreflect.MessageDescriptor{described.Input(), described.Output()} {
		if err := r.message(message); err != nil {
			return nil, err
		}
	}
	// Whoever reads an option finds it, also when Go has read the contract before it knew the option.
	written, err := proto.Marshal(described.Options())
	if err != nil {
		return nil, unreadable("%s: %w", method.Path, err)
	}
	method.options = &descriptorpb.MethodOptions{}
	if err := (proto.UnmarshalOptions{Resolver: r.carriedOut}).Unmarshal(written, method.options); err != nil {
		return nil, unreadable("%s: %w", method.Path, err)
	}
	return method, nil
}

// typeOf gives the type of a message in Go, and makes one when its code is not there.
func typeOf(message protoreflect.MessageDescriptor) protoreflect.MessageType {
	if known, err := protoregistry.GlobalTypes.FindMessageByName(message.FullName()); err == nil {
		return known
	}
	return dynamicpb.NewMessageType(message)
}

func (r *reader) message(message protoreflect.MessageDescriptor) error {
	name := string(message.FullName())
	if r.seen[message.FullName()] {
		return nil
	}
	r.seen[message.FullName()] = true
	if err := r.at(name, message); err != nil {
		return err
	}
	for oneof := range each(message.Oneofs()) {
		if err := r.at(string(oneof.FullName()), oneof); err != nil {
			return err
		}
	}
	for field := range each(message.Fields()) {
		if err := r.at(string(field.FullName()), field); err != nil {
			return err
		}
		if field.IsMap() {
			field = field.MapValue()
		}
		if of := field.Enum(); of != nil {
			if err := r.enum(of); err != nil {
				return err
			}
		}
		if of := field.Message(); of != nil {
			if err := r.message(of); err != nil {
				return err
			}
		}
	}
	return rulesHold(message)
}

func (r *reader) enum(enum protoreflect.EnumDescriptor) error {
	if r.seen[enum.FullName()] {
		return nil
	}
	r.seen[enum.FullName()] = true
	if err := r.at(string(enum.FullName()), enum); err != nil {
		return err
	}
	for value := range each(enum.Values()) {
		// To proto it is a neighbour of its enum, and nobody looks for it there.
		if err := r.at(fmt.Sprintf("%s.%s", enum.FullName(), value.Name()), value); err != nil {
			return err
		}
	}
	return nil
}

// at refuses an option at this place that nobody carries out.
func (r *reader) at(place string, described protoreflect.Descriptor) error {
	options := described.Options().ProtoReflect()
	of := options.Descriptor().FullName()
	// Go knows by itself only those whose code is there, and has the others as numbers.
	names := map[protoreflect.FieldNumber]protoreflect.FullName{}
	options.Range(func(field protoreflect.FieldDescriptor, _ protoreflect.Value) bool {
		if field.IsExtension() {
			names[field.Number()] = field.FullName()
		}
		return true
	})
	for unknown := options.GetUnknown(); len(unknown) > 0; {
		number, _, length := protowire.ConsumeField(unknown)
		if length < 0 {
			return unreadable("the options of %s: %w", place, protowire.ParseError(length))
		}
		names[number] = protoreflect.FullName(fmt.Sprint(number))
		unknown = unknown[length:]
	}
	// Two options may have the same number, each in a program of its own. Which one it is, the contract says.
	for _, option := range r.contract.Options {
		if _, used := names[option.Number]; used && option.Of == of {
			names[option.Number] = option.Name
		}
	}
	for _, number := range slices.Sorted(maps.Keys(names)) {
		if _, err := r.carriedOut.FindExtensionByName(names[number]); err != nil {
			return fmt.Errorf("%s has the option %s, and no extension of the program carries it out", place, names[number])
		}
	}
	return nil
}

// rulesHold refuses a rule that is wrong. protovalidate tells of one only when it checks such a message, and
// of one that stands in another only when there is one: each kind is asked for an empty one.
func rulesHold(message protoreflect.MessageDescriptor) error {
	err := protovalidate.Validate(dynamicpb.NewMessage(message))
	if wrong := (*protovalidate.CompilationError)(nil); errors.As(err, &wrong) {
		return unreadable("the rules of %s: %s", message.FullName(), strings.TrimPrefix(wrong.Error(), "compilation error: "))
	}
	return nil
}

// each goes through a list of descriptors.
func each[One any](list interface {
	Len() int
	Get(place int) One
},
) iter.Seq[One] {
	return func(yield func(One) bool) {
		for place := range list.Len() {
			if !yield(list.Get(place)) {
				return
			}
		}
	}
}
