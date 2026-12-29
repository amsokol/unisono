package main

import (
	"bytes"
	"cmp"
	"fmt"
	"slices"
	"strings"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// narrowerField says which limits of a field let less through than they did.
func narrowerField(is, was *validate.FieldRules) []string {
	if isIgnored(is) {
		return nil
	}
	if isIgnored(was) {
		if len(narrower(is.ProtoReflect(), (&validate.FieldRules{}).ProtoReflect())) == 0 {
			return nil
		}
		return []string{"IGNORE_ALWAYS has switched its limits off, and does so no longer"}
	}
	limits := narrower(is.ProtoReflect(), was.ProtoReflect())
	switch then := was.GetIgnore(); {
	case then == validate.Ignore_IGNORE_IF_ZERO_VALUE && is.GetIgnore() != then:
		return append(limits, "a zero was let through whatever the limits say, and now they hold for it too")
	default:
		return limits
	}
}

// narrower goes through the rules of protovalidate, whatever kind of field they are for.
func narrower(is, was protoreflect.Message) []string {
	all := narrowerRange(is, was)
	for rule, value := range is.Range {
		all = append(all, narrowerRule(rule, value, was)...)
	}
	// The one rule that holds as long as nobody switches it off.
	if strict := is.Descriptor().Fields().ByName("strict"); strict != nil && isOff(was, strict) && !isOff(is, strict) {
		all = append(all, "strict was false, and is true when it is not said")
	}
	if own := is.GetUnknown(); len(own) > 0 && !bytes.Equal(own, was.GetUnknown()) {
		all = append(all, "a rule of the application's own is not the same")
	}
	// Range has another order each time.
	slices.Sort(all)
	return all
}

func isOff(rules protoreflect.Message, rule protoreflect.FieldDescriptor) bool {
	return rules.Has(rule) && !rules.Get(rule).Bool()
}

// narrowerRule knows of a smallest, a largest and a list when they let more through. Any other rule
// has to be the same or to go: nobody can see how two patterns stand to each other.
func narrowerRule(rule protoreflect.FieldDescriptor, is protoreflect.Value, message protoreflect.Message) []string {
	name, was := string(rule.Name()), message.Get(rule)
	switch {
	case slices.Contains([]string{"example", "ignore", "strict", "gt", "gte", "lt", "lte"}, name):
		return nil
	case rule.IsList():
		return narrowerList(name, is.List(), was.List())
	case rule.Message() != nil && rule.Message().ParentFile().Package() == "buf.validate":
		field, isField := is.Message().Interface().(*validate.FieldRules)
		if !isField {
			return narrower(is.Message(), was.Message())
		}
		// Of the elements of a list, or of the keys or the values of a map.
		then, _ := was.Message().Interface().(*validate.FieldRules)
		all := narrowerField(field, then)
		for i, why := range all {
			all[i] = name + ": " + why
		}
		return all
	case rule.Kind() == protoreflect.BoolKind && name != "const" && !is.Bool():
		return nil
	// Where no smallest is said, it is zero.
	case !rule.IsExtension() && strings.HasPrefix(name, "min_") && compare(is, was) <= 0:
		return nil
	case !message.Has(rule):
		return []string{name + " is new"}
	case is.Equal(was),
		!rule.IsExtension() && (strings.HasPrefix(name, "max_") || name == "within") && compare(is, was) > 0:
		return nil
	default:
		return []string{fmt.Sprintf("%s was %s and is %s", name, text(was), text(is))}
	}
}

// An end of a range, `gt` or `gte`, `lt` or `lte`. Without a name there is none.
type end struct {
	name  protoreflect.Name
	value protoreflect.Value
}

func endOf(rules protoreflect.Message, names ...protoreflect.Name) end {
	for _, name := range names {
		if rule := rules.Descriptor().Fields().ByName(name); rule != nil && rules.Has(rule) {
			return end{name: name, value: rules.Get(rule)}
		}
	}
	return end{}
}

func (e end) String() string { return string(e.name) + " " + text(e.value) }

// narrowerRange looks at both ends together: `gt: 10` with `lt: 5` lets through what is not between
// them, and there less is more.
func narrowerRange(is, was protoreflect.Message) []string {
	low, high := endOf(is, "gt", "gte"), endOf(is, "lt", "lte")
	before, above := endOf(was, "gt", "gte"), endOf(was, "lt", "lte")
	if isOutside(low, high) || isOutside(before, above) {
		if isSame(low, before) && isSame(high, above) {
			return nil
		}
		return []string{"it has a range that goes around what is refused, and that is not the same"}
	}
	return append(narrowerEnd(low, before, 1), narrowerEnd(high, above, -1)...)
}

func isOutside(low, high end) bool {
	return low.name != "" && high.name != "" && compare(low.value, high.value) > 0
}

func isSame(one, other end) bool {
	return one.name == other.name && (one.name == "" || one.value.Equal(other.value))
}

// narrowerEnd takes 1 for the lower end, which lets less through when it is larger, and -1 for the
// upper one.
func narrowerEnd(is, was end, direction int) []string {
	if is.name == "" {
		return nil
	}
	if was.name == "" {
		return []string{string(is.name) + " is new"}
	}
	isOpen := func(e end) bool { return e.name == "gt" || e.name == "lt" }
	further := compare(is.value, was.value) * direction
	if further > 0 || further == 0 && isOpen(is) && !isOpen(was) {
		return []string{fmt.Sprintf("it was %s and is %s", was, is)}
	}
	return nil
}

// narrowerList looks for what has gone from the values that are let through, and for what has come to
// all else, for that refuses something.
func narrowerList(name string, is, was protoreflect.List) []string {
	if name == "in" && was.Len() == 0 {
		return []string{"in is new"}
	}
	from, to, why := is, was, "%s has %s now"
	if name == "in" {
		from, to, why = was, is, "%s has lost %s"
	}
	var all []string
	for i := range from.Len() {
		if value := from.Get(i); !contains(to, value) {
			all = append(all, fmt.Sprintf(why, name, text(value)))
		}
	}
	return all
}

func contains(list protoreflect.List, value protoreflect.Value) bool {
	for i := range list.Len() {
		if text(list.Get(i)) == text(value) || isWiderOneof(value, list.Get(i)) {
			return true
		}
	}
	return false
}

// isWiderOneof says whether a message keeps to a rule because it has kept to the one that was: at most
// one of the same fields or of fewer, or exactly one of the same.
func isWiderOneof(is, was protoreflect.Value) bool {
	message, isMessage := is.Interface().(protoreflect.Message)
	if !isMessage {
		return false
	}
	now, isOneof := message.Interface().(*validate.MessageOneofRule)
	if !isOneof {
		return false
	}
	then, _ := was.Message().Interface().(*validate.MessageOneofRule)
	isSame := then.GetRequired() && areIn(now.GetFields(), then.GetFields())
	return areIn(then.GetFields(), now.GetFields()) && (!now.GetRequired() || isSame)
}

// areIn says whether all of these names are among the others.
func areIn(others, names []string) bool {
	return !slices.ContainsFunc(names, func(name string) bool { return !slices.Contains(others, name) })
}

// text gives a value as a person reads it. Of an expression only that: its words are no limit.
func text(value protoreflect.Value) string {
	message, isMessage := value.Interface().(protoreflect.Message)
	if !isMessage {
		return value.String()
	}
	switch rule := message.Interface().(type) {
	case *validate.Rule:
		return rule.GetExpression()
	case *validate.MessageOneofRule:
		many := "at most"
		if rule.GetRequired() {
			many = "exactly"
		}
		return many + " one of " + strings.Join(rule.GetFields(), ", ")
	default:
		return protojson.Format(rule)
	}
}

// compare is for numbers, and for a Duration or a Timestamp.
func compare(one, other protoreflect.Value) int {
	switch value := one.Interface().(type) {
	case protoreflect.Message:
		return slices.Compare(moment(value), moment(other.Message()))
	case int32, int64:
		return cmp.Compare(one.Int(), other.Int())
	case uint32, uint64:
		return cmp.Compare(one.Uint(), other.Uint())
	default:
		return cmp.Compare(one.Float(), other.Float())
	}
}

// moment gives the seconds and the nanoseconds.
func moment(value protoreflect.Message) []int64 {
	fields := value.Descriptor().Fields()
	return []int64{value.Get(fields.ByNumber(1)).Int(), value.Get(fields.ByNumber(2)).Int()}
}
