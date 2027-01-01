package description

import (
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"slices"

	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/types/descriptorpb"

	"github.com/amsokol/unisono/protoc/contract"
	"github.com/amsokol/unisono/protoc/options"
)

const (
	// The fields by which whoever listens goes on where they were. An agent does not hear of them: it says
	// only which events it wants.
	afterField, limitField = "after", "limit"
	eventsField, markField = "events", "mark"
	sayRequired            = "(buf.validate.field).required = true"
)

// Such a name stands in a header of HTTP as it is.
var eventName = regexp.MustCompile(`^[a-z0-9_]+(\.[a-z0-9_]+)*$`)

// A method that tells events.
type tells struct {
	name   string
	method protoreflect.MethodDescriptor
	// The message that each event is.
	one protoreflect.MessageDescriptor
	// How many the method gives at most.
	limit int32
}

// events finds the methods that tell some, and refuses those at which nobody could go on where they were.
func events(methods []protoreflect.MethodDescriptor) (map[protoreflect.FullName]*tells, error) {
	all, seen := map[protoreflect.FullName]*tells{}, map[string]protoreflect.FullName{}
	for _, method := range methods {
		event, err := eventOf(method)
		if err != nil {
			return nil, err
		}
		if event == nil {
			continue
		}
		if other, taken := seen[event.name]; taken {
			return nil, fmt.Errorf("%s and %s would be one event: %s", other, method.FullName(), event.name)
		}
		seen[event.name] = method.FullName()
		all[method.FullName()] = event
	}
	return all, nil
}

func eventOf(method protoreflect.MethodDescriptor) (*tells, error) {
	name, isTold := options.EventOf(method)
	if !isTold {
		if isForAgents(method) {
			return nil, fmt.Errorf("%s is an event for agents, and does not say which one: set (unisono.event.v1.tells)",
				method.FullName())
		}
		return nil, nil
	}
	if !eventName.MatchString(name) {
		return nil, fmt.Errorf("%s tells the event %q: such a name has small letters, digits and _, "+
			"and dots between its words, as order.decided has", method.FullName(), name)
	}
	if levelOf(method) != descriptorpb.MethodOptions_NO_SIDE_EFFECTS {
		return nil, fmt.Errorf("%s is asked again and again for the event %s, "+
			"so it only reads: idempotency_level = NO_SIDE_EFFECTS", method.FullName(), name)
	}
	limit, err := limitOf(method.Input())
	if err != nil {
		return nil, err
	}
	if limit < 1 {
		return nil, fmt.Errorf("%s tells the event %s, so %s has string after, which may be left out, "+
			"and int32 limit with its highest value, (buf.validate.field).int32.lte",
			method.FullName(), name, method.Input().FullName())
	}
	if err := anyLimit(method.Input()); err != nil {
		return nil, err
	}
	if err := free(method.Input(), afterField, limitField); err != nil {
		return nil, err
	}
	answer := method.Output()
	marked, err := always(single(answer, markField, protoreflect.StringKind))
	if err != nil {
		return nil, err
	}
	list := answer.Fields().ByJSONName(eventsField)
	if !marked || list == nil || !list.IsList() || list.Message() == nil || answer.Fields().Len() != 2 {
		return nil, fmt.Errorf("%s tells the event %s, so %s has a list of messages called events, "+
			"and string mark with %s, and nothing else, for nobody would hear of it",
			method.FullName(), name, answer.FullName(), sayRequired)
	}
	if err := maybeNone(list, limit); err != nil {
		return nil, err
	}
	one := list.Message()
	known, err := always(single(one, "eventId", protoreflect.StringKind))
	if err != nil {
		return nil, err
	}
	happened := single(one, "happenedAt", protoreflect.MessageKind)
	if happened != nil && happened.Message().FullName() != "google.protobuf.Timestamp" {
		happened = nil
	}
	dated, err := always(happened)
	if err != nil {
		return nil, err
	}
	if !known || !dated {
		return nil, fmt.Errorf("%s tells the event %s, so %s has string event_id "+
			"and google.protobuf.Timestamp happened_at, both with %s",
			method.FullName(), name, one.FullName(), sayRequired)
	}
	return &tells{name: name, method: method, one: one, limit: limit}, nil
}

// Told gives the name of the event that this method tells and how many of them it gives at most, with the fields by which
// whoever listens goes on, and nil when it tells none.
func Told(method protoreflect.MethodDescriptor) (*Event, error) {
	told, err := eventOf(method)
	if told == nil || err != nil {
		return nil, err
	}
	asks, says := method.Input().Fields(), method.Output().Fields()
	return &Event{
		Name: told.name, Most: told.limit,
		After: asks.ByJSONName(afterField), Limit: asks.ByJSONName(limitField),
		Events: says.ByJSONName(eventsField), Mark: says.ByJSONName(markField),
	}, nil
}

// An Event is what the code of a contract has to know of one.
type Event struct {
	Name                       string
	Most                       int32
	After, Limit, Events, Mark protoreflect.FieldDescriptor
}

// isForAgents tells whether an agent can subscribe to the event of this method.
func isForAgents(method protoreflect.MethodDescriptor) bool {
	return options.Number(method, options.Event) != 0
}

// limitOf gives how many events can be asked for at most, or 0 when the question has not the fields by
// which whoever listens goes on where they were.
func limitOf(question protoreflect.MessageDescriptor) (int32, error) {
	after := single(question, afterField, protoreflect.StringKind)
	limit := single(question, limitField, protoreflect.Int32Kind)
	if after == nil || limit == nil {
		return 0, nil
	}
	if needed, err := always(after); needed || err != nil {
		return 0, err
	}
	rules, err := rulesOf(limit)
	return rules.GetInt32().GetLte(), err
}

// anyLimit refuses rules under which nobody could say each number of events up to the highest.
func anyLimit(question protoreflect.MessageDescriptor) error {
	limit := single(question, limitField, protoreflect.Int32Kind)
	rules, err := rulesOf(limit)
	if err != nil {
		return err
	}
	numbers := proto.CloneOf(rules.GetInt32())
	numbers.ClearLessThan()
	numbers.SetExample(nil)
	if numbers.GetGte() == 1 {
		numbers.ClearGreaterThan()
	}
	if proto.Size(numbers) > 0 || len(rules.GetCel()) > 0 || len(rules.GetCelExpression()) > 0 {
		return fmt.Errorf("%s is what whoever listens says, any number from 1 to the highest, "+
			"so of its limits only int32.lte is there, and gte: 1", limit.FullName())
	}
	return nil
}

// free refuses fields that may not come together with another one: the agent does not hear of them, and
// could not know why its choice is wrong.
func free(question protoreflect.MessageDescriptor, names ...string) error {
	rules, err := protovalidate.ResolveMessageRules(question)
	if err != nil {
		return fmt.Errorf("%s: %w", question.FullName(), err)
	}
	for _, name := range names {
		field := question.Fields().ByJSONName(name)
		within := field.ContainingOneof()
		isOne := within != nil && !within.IsSynthetic()
		for _, one := range rules.GetOneof() {
			isOne = isOne || slices.Contains(one.GetFields(), string(field.Name()))
		}
		if isOne {
			return fmt.Errorf("%s stands in a oneof, but it comes together with whatever else is asked",
				field.FullName())
		}
	}
	return nil
}

// maybeNone refuses a list of events that could not be empty, or not as long as anybody may ask for.
func maybeNone(list protoreflect.FieldDescriptor, limit int32) error {
	rules, err := rulesOf(list)
	if err != nil {
		return err
	}
	if rules.GetRequired() || rules.GetRepeated().GetMinItems() > 0 {
		return fmt.Errorf("%s is empty when nothing has happened, "+
			"so neither (buf.validate.field).required nor repeated.min_items fits it", list.FullName())
	}
	most := rules.GetRepeated().GetMaxItems()
	if rules.GetRepeated().HasMaxItems() && most < math.MaxInt32 && int32(most) < limit {
		return fmt.Errorf("%s has at most %d, and %s asks for up to %d", list.FullName(), most, limitField, limit)
	}
	return nil
}

// single gives the field with this name in JSON, when it is of this kind and is there once.
func single(in protoreflect.MessageDescriptor, name string, kind protoreflect.Kind) protoreflect.FieldDescriptor {
	field := in.Fields().ByJSONName(name)
	if field == nil || field.Kind() != kind || field.IsList() || field.IsMap() {
		return nil
	}
	return field
}

// always says whether there is such a field, and it is never left out.
func always(field protoreflect.FieldDescriptor) (bool, error) {
	if field == nil {
		return false, nil
	}
	rules, err := rulesOf(field)
	return rules.GetRequired(), err
}

// described gives the event as an agent sees it.
func (t *tells) described(questions, answers schemas) (*event, error) {
	input, err := questions.of(t.method.Input())
	if err != nil {
		return nil, err
	}
	if err := without(input, afterField, limitField); err != nil {
		return nil, err
	}
	payload, err := answers.of(t.one)
	if err != nil {
		return nil, err
	}
	return &event{
		Name:          t.name,
		Description:   describe(t.method),
		InputSchema:   input,
		PayloadSchema: payload,
		Meta:          eventMeta{Method: contract.Path(t.method), Limit: t.limit},
	}, nil
}

// without takes fields out of a schema.
func without(of *schema, names ...string) error {
	const properties, required = "properties", "required"
	fields := newSchema()
	if written, there := of.Get(properties); there {
		if err := json.Unmarshal(written, fields); err != nil {
			return err
		}
	}
	for _, name := range names {
		fields.Delete(name)
	}
	left, err := json.Marshal(fields)
	if err != nil {
		return err
	}
	of.Set(properties, left)
	written, there := of.Get(required)
	if !there {
		return nil
	}
	var needed []string
	if err := json.Unmarshal(written, &needed); err != nil {
		return err
	}
	needed = slices.DeleteFunc(needed, func(name string) bool { return slices.Contains(names, name) })
	if len(needed) == 0 {
		of.Delete(required)
		return nil
	}
	left, err = json.Marshal(needed)
	if err != nil {
		return err
	}
	of.Set(required, left)
	return nil
}
