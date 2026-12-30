package main

import (
	"fmt"
	"slices"
	"strings"

	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

// What a server of MCP has to know of a method that only begins its work, so that it can make a task
// of it. Fields are named as JSON has them.
type goesOn struct {
	// The path of the method that tells how the work stands.
	In string `json:"in"`
	// The name under which it takes the number of the work. It takes nothing else.
	Asks string `json:"asks"`
	// Where the number stands in an answer.
	Number []string `json:"number"`
	// Where an answer says how the work stands.
	State []string `json:"state"`
	// The values there at which the work goes on, with what is told to those who wait.
	While map[string]string `json:"while"`

	state protoreflect.EnumDescriptor
}

const (
	sayIn = "(unisono.mcp.v1.goes_on_in)"
	sayOn = "(unisono.mcp.v1.goes_on)"
)

// workOf reads what a contract says of the work of a method, and refuses what no task could be made
// of. It gives nothing for a method whose answer ends its work.
func workOf(method protoreflect.MethodDescriptor) (*goesOn, error) {
	next := options.Text(method, options.GoesOnIn)
	if next == "" {
		return nil, nil
	}
	service, _ := method.Parent().(protoreflect.ServiceDescriptor)
	tells := service.Methods().ByName(protoreflect.Name(next))
	if tells == nil {
		return nil, fmt.Errorf("%s goes on in %s, and %s has no method of this name", method.FullName(), next, service.FullName())
	}
	if levelOf(method) == descriptorpb.MethodOptions_NO_SIDE_EFFECTS {
		return nil, fmt.Errorf("%s only reads, so it begins no work that could go on in %s", method.FullName(), next)
	}
	if options.Number(method, options.Tool) == 0 || options.Number(tells, options.Tool) == 0 {
		return nil, fmt.Errorf("%s goes on in %s, so both have to be tools: "+
			"an agent that knows no tasks asks by itself how the work stands", method.FullName(), next)
	}
	if levelOf(tells) != descriptorpb.MethodOptions_NO_SIDE_EFFECTS {
		return nil, fmt.Errorf("%s is asked again and again how the work of %s stands, "+
			"so it only reads: idempotency_level = NO_SIDE_EFFECTS", tells.FullName(), method.Name())
	}
	asked := tells.Input().Fields()
	if asked.Len() != 1 || asked.Get(0).Kind() != protoreflect.StringKind || asked.Get(0).IsList() {
		return nil, fmt.Errorf("%s is asked by the number of the work alone, so %s has one field, and it is a string",
			tells.FullName(), tells.Input().FullName())
	}
	answer := method.Output()
	if !sameFields(answer, tells.Output()) {
		return nil, fmt.Errorf("%s gives an agent the answer of %s, so %s has the same fields as %s",
			tells.FullName(), method.Name(), tells.Output().FullName(), answer.FullName())
	}
	by := asked.Get(0)
	numbers := places(answer, func(field protoreflect.FieldDescriptor) bool {
		return field.Name() == by.Name() && field.Kind() == protoreflect.StringKind
	})
	if len(numbers) != 1 {
		return nil, fmt.Errorf("%s is asked by %s, and %s has to give it once: here %s",
			tells.FullName(), by.Name(), answer.FullName(), named(numbers, "no string has this name"))
	}
	states := places(answer, func(field protoreflect.FieldDescriptor) bool {
		return field.Enum() != nil && len(marked(field.Enum())) > 0
	})
	if len(states) != 1 {
		return nil, fmt.Errorf("%s goes on in %s, so %s says once whether the work goes on, "+
			"by a field with an enum that has %s at some values: here %s",
			method.FullName(), next, answer.FullName(), sayOn, named(states, "no field has one"))
	}
	for _, place := range [][]protoreflect.FieldDescriptor{numbers[0], states[0]} {
		if err := alwaysThere(answer, place); err != nil {
			return nil, err
		}
	}
	state := states[0][len(states[0])-1].Enum()
	while, err := whileOf(state)
	if err != nil {
		return nil, err
	}
	return &goesOn{
		In:     contract.Path(tells),
		Asks:   by.JSONName(),
		Number: inJSON(numbers[0]),
		State:  inJSON(states[0]),
		While:  while,
		state:  state,
	}, nil
}

func levelOf(method protoreflect.MethodDescriptor) descriptorpb.MethodOptions_IdempotencyLevel {
	level, _ := method.Options().(*descriptorpb.MethodOptions)
	return level.GetIdempotencyLevel()
}

// sameFields says whether an answer of the one message is also one of the other: the same fields, with
// the same limits. How the messages are called does not count.
func sameFields(one, other protoreflect.MessageDescriptor) bool {
	fields := func(message protoreflect.MessageDescriptor) *descriptorpb.DescriptorProto {
		all := protodesc.ToDescriptorProto(message)
		var entries []*descriptorpb.DescriptorProto
		for i, field := range all.GetField() {
			// The entries of a map are a message inside of this one, and have its name in theirs.
			if of := message.Fields().Get(i); of.IsMap() {
				entries = append(entries, protodesc.ToDescriptorProto(of.Message()))
				field.TypeName = nil
			}
		}
		return &descriptorpb.DescriptorProto{Field: all.GetField(), OneofDecl: all.GetOneofDecl(), NestedType: entries}
	}
	return proto.Equal(fields(one), fields(other))
}

// places gives the way to each such field in an answer, through messages that are there once. In a
// list or a map nobody could say which one is meant.
func places(in protoreflect.MessageDescriptor, is func(protoreflect.FieldDescriptor) bool) [][]protoreflect.FieldDescriptor {
	var found [][]protoreflect.FieldDescriptor
	var look func(protoreflect.MessageDescriptor, []protoreflect.FieldDescriptor)
	look = func(message protoreflect.MessageDescriptor, way []protoreflect.FieldDescriptor) {
		for i := range message.Fields().Len() {
			field := message.Fields().Get(i)
			// A message may have itself inside.
			again := slices.ContainsFunc(way, func(one protoreflect.FieldDescriptor) bool { return one.FullName() == field.FullName() })
			if field.IsList() || field.IsMap() || again {
				continue
			}
			here := append(slices.Clone(way), field)
			if is(field) {
				found = append(found, here)
			}
			if field.Message() != nil {
				look(field.Message(), here)
			}
		}
	}
	look(in, nil)
	return found
}

// alwaysThere refuses a field that an answer may leave out, by itself or with a message around it. Without
// the state or the number nobody could tell whether the work has ended.
func alwaysThere(answer protoreflect.MessageDescriptor, place []protoreflect.FieldDescriptor) error {
	for i, field := range place {
		rules, err := protovalidate.ResolveFieldRules(field)
		if err != nil {
			return fmt.Errorf("%s: %w", field.FullName(), err)
		}
		if !heeded(rules).GetRequired() {
			return fmt.Errorf("%s may come without %s, and then nobody could follow the work: "+
				"(buf.validate.field).required = true belongs at %s", answer.FullName(), inWords(place[:i+1]), field.FullName())
		}
	}
	return nil
}

// named gives the places in the words of the contract: order.id and order.reader.id.
func named(places [][]protoreflect.FieldDescriptor, none string) string {
	if len(places) == 0 {
		return none
	}
	var all []string
	for _, place := range places {
		all = append(all, inWords(place))
	}
	return "it is " + strings.Join(all, " and ")
}

func inWords(place []protoreflect.FieldDescriptor) string {
	var names []string
	for _, field := range place {
		names = append(names, string(field.Name()))
	}
	return strings.Join(names, ".")
}

func inJSON(place []protoreflect.FieldDescriptor) []string {
	var names []string
	for _, field := range place {
		names = append(names, field.JSONName())
	}
	return names
}

// marked gives the values at which the work goes on.
func marked(state protoreflect.EnumDescriptor) []protoreflect.EnumValueDescriptor {
	var values []protoreflect.EnumValueDescriptor
	for i := range state.Values().Len() {
		if value := state.Values().Get(i); options.Number(value, options.GoesOn) != 0 {
			values = append(values, value)
		}
	}
	return values
}

// whileOf gives these values, each with its comment.
func whileOf(state protoreflect.EnumDescriptor) (map[string]string, error) {
	while := map[string]string{}
	for _, value := range marked(state) {
		told := comment(value)
		if told == "" {
			return nil, fmt.Errorf("%s.%s has %s, so its comment is told to those who wait, and it has none",
				state.FullName(), value.Name(), sayOn)
		}
		while[string(value.Name())] = told
	}
	for i := range state.Values().Len() {
		value := state.Values().Get(i)
		if _, goes := while[string(value.Name())]; !goes && !saysNothing(value) {
			return while, nil
		}
	}
	return nil, fmt.Errorf("%s has %s at every value, so no work would ever end", state.FullName(), sayOn)
}

// works reads the work of each method that begins some. A state that no method begins is refused: whoever
// has marked it waits for a task that would never be.
func works(c *contract.Contract, methods []protoreflect.MethodDescriptor) (map[protoreflect.FullName]*goesOn, error) {
	all, states := map[protoreflect.FullName]*goesOn{}, map[protoreflect.FullName]bool{}
	for _, method := range methods {
		work, err := workOf(method)
		if err != nil {
			return nil, err
		}
		if work != nil {
			all[method.FullName()] = work
			states[work.state.FullName()] = true
		}
	}
	enums, err := c.Enums()
	if err != nil {
		return nil, err
	}
	for _, state := range enums {
		if goes := marked(state); len(goes) > 0 && !states[state.FullName()] {
			return nil, fmt.Errorf("%s.%s has %s, and no method says with %s that it begins such work",
				state.FullName(), goes[0].Name(), sayOn, sayIn)
		}
	}
	return all, nil
}
