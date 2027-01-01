package main

import (
	"context"
	"iter"
	"slices"
	"strings"

	"buf.build/gen/go/bufbuild/protovalidate/protocolbuffers/go/buf/validate"
	"buf.build/go/bufplugin/check"
	"buf.build/go/bufplugin/check/checkutil"
	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/protoc/options"
)

// The changes that break whoever calls, and that buf cannot know of: it does not know what our options
// mean, nor the limits.
var (
	breaking = &check.CategorySpec{
		ID:      "UNISONO_BREAKING",
		Purpose: "Checks that a contract still gives its callers what they had, and still takes what they send.",
	}
	breakingRules = []*check.RuleSpec{
		breaks("UNISONO_CALLERS_NO_FEWER", "Checks that whoever could call a method still can.", checkFewerCallers),
		breaks("UNISONO_PERMISSION_SAME", "Checks that whoever has the permission for a method still has it, and an agent still finds it.", checkOtherPermission),
		breaks("UNISONO_PROBLEM_NO_DELETE", "Checks that a method still has the errors that its callers look for.", checkGoneProblems),
		breaks("UNISONO_TOOL_NO_DELETE", "Checks that an agent still has the tools that it had.", checkGoneTool),
		breaks("UNISONO_EVENT_NO_DELETE", "Checks that an agent still hears of the events that it has subscribed to.", checkGoneEvent),
		breaks("UNISONO_INPUT_LIMITS_NO_NARROWER", "Checks that a method still takes whatever it took.", checkNarrowerInput),
		breaks("UNISONO_ANSWER_REQUIRED_NO_DELETE", "Checks that an answer still has what was always there.", checkGoneAnswer),
		{
			ID:          "UNISONO_PACKAGE_MESSAGES_NO_DELETE",
			CategoryIDs: []string{breaking.ID},
			Purpose:     "Checks that a package does not lose all its messages.",
			Type:        check.RuleTypeBreaking,
			Handler:     check.RuleHandlerFunc(checkEmptiedPackages),
		},
	}
)

// breaks gives a rule that looks at each method as it is and as it was. That one is gone, or that a
// field has another type, is said by the rules of buf.
func breaks(id, purpose string, look func(is, was protoreflect.MethodDescriptor) ([]string, error)) *check.RuleSpec {
	return &check.RuleSpec{
		ID:          id,
		CategoryIDs: []string{breaking.ID},
		Purpose:     purpose,
		Type:        check.RuleTypeBreaking,
		Handler: checkutil.NewMethodPairRuleHandler(func(
			_ context.Context, answer check.ResponseWriter, _ check.Request, is, was protoreflect.MethodDescriptor,
		) error {
			broken, err := look(is, was)
			for _, why := range broken {
				answer.AddAnnotation(
					check.WithMessagef("Method %q may break its callers: %s.", is.Name(), why),
					check.WithDescriptor(is),
					check.WithAgainstDescriptor(was),
				)
			}
			return err
		}, checkutil.WithoutImports()),
	}
}

// checkEmptiedPackages names a package that has lost all its messages. PACKAGE_MESSAGE_NO_DELETE of buf 1.76 compares them
// only when the package still has one, and PACKAGE_NO_DELETE only looks for the package itself.
func checkEmptiedPackages(_ context.Context, answer check.ResponseWriter, request check.Request) error {
	now, then := map[protoreflect.FullName]protoreflect.FileDescriptor{}, map[protoreflect.FullName][]string{}
	has := map[protoreflect.FullName]bool{}
	for _, one := range request.FileDescriptors() {
		file := one.ProtoreflectFileDescriptor()
		now[file.Package()] = file
		has[file.Package()] = has[file.Package()] || file.Messages().Len() > 0
	}
	for _, one := range request.AgainstFileDescriptors() {
		file := one.ProtoreflectFileDescriptor()
		for i := range file.Messages().Len() {
			if !one.IsImport() {
				then[file.Package()] = append(then[file.Package()], string(file.Messages().Get(i).Name()))
			}
		}
	}
	for name, messages := range then {
		if file := now[name]; file != nil && !has[name] {
			slices.Sort(messages)
			answer.AddAnnotation(
				check.WithMessagef("The package %q has lost all its messages: %s.", name, strings.Join(messages, ", ")),
				check.WithDescriptor(file),
			)
		}
	}
	return nil
}

func checkFewerCallers(is, was protoreflect.MethodDescriptor) ([]string, error) {
	if options.Number(was, options.Callers) == options.Anyone && options.Number(is, options.Callers) != options.Anyone {
		return []string{"anyone could call it, and now only who has signed in"}, nil
	}
	return nil, nil
}

// checkOtherPermission says nothing of a method that names its first permission: how it was protected before nobody
// can see, and whoever decides gives the permission before the program asks for it.
func checkOtherPermission(is, was protoreflect.MethodDescriptor) ([]string, error) {
	now, then := options.PermissionOf(is, options.ToCall), options.PermissionOf(was, options.ToCall)
	if then == nil || now == nil {
		return nil, nil
	}
	var other []string
	switch {
	case now.Needs == "":
	case then.Needs == "":
		other = append(other, "it needed no permission, and now "+now.Needs)
	case now.Needs != then.Needs:
		other = append(other, "it needed the permission "+then.Needs+", and now "+now.Needs)
	case about(now) != about(then):
		other = append(other, "its permission was one "+about(then)+", and now one "+about(now))
	}
	finds, found := whoFinds(is), whoFinds(was)
	isSaid := options.PermissionOf(is, options.ToSee) != nil || options.PermissionOf(was, options.ToSee) != nil
	switch {
	// Without a word for it whoever may call it finds it, and of that something is said already.
	case !isSaid, finds == "", finds == found:
	case found == "":
		other = append(other, "every agent found it in a list, and now needs "+finds)
	default:
		other = append(other, "an agent with the permission "+found+" found it in a list, and now needs "+finds)
	}
	return other, nil
}

func about(permission *options.Permission) string {
	if permission.On == nil {
		return "for everything"
	}
	return "on a " + permission.On.Type + " by " + permission.On.ID
}

// whoFinds gives the permission by which an agent finds a method, and "" when it needs none.
func whoFinds(method protoreflect.MethodDescriptor) string {
	if toSee := options.PermissionOf(method, options.ToSee); toSee != nil {
		return toSee.Needs
	}
	if toCall := options.PermissionOf(method, options.ToCall); toCall != nil {
		return toCall.Needs
	}
	return ""
}

func checkGoneProblems(is, was protoreflect.MethodDescriptor) ([]string, error) {
	var gone []string
	for _, name := range options.Texts(was, options.Problems) {
		if !slices.Contains(options.Texts(is, options.Problems), name) {
			gone = append(gone, "they may look for the error "+name+", which is gone")
		}
	}
	return gone, nil
}

func checkGoneTool(is, was protoreflect.MethodDescriptor) ([]string, error) {
	if options.Number(was, options.Tool) != 0 && options.Number(is, options.Tool) == 0 {
		return []string{"it was a tool of MCP, and is none now"}, nil
	}
	return nil, nil
}

func checkGoneEvent(is, was protoreflect.MethodDescriptor) ([]string, error) {
	before, wasTold := options.EventOf(was)
	now, isTold := options.EventOf(is)
	if wasTold && (!isTold || now != before) {
		return []string{"it tells the event " + before + " no more, so an agent that listens hears nothing, " +
			"or loses its place when another method tells of it"}, nil
	}
	return nil, nil
}

// checkNarrowerInput says "may", because of some limits nobody can see how they stand to each other.
func checkNarrowerInput(is, was protoreflect.MethodDescriptor) ([]string, error) {
	var narrower []string
	for one := range messages(is.Input(), was.Input()) {
		found, err := one.narrower()
		if err != nil {
			return nil, err
		}
		for _, why := range found {
			narrower = append(narrower, "it may take less than it did: "+one.path+why)
		}
	}
	return narrower, nil
}

// checkGoneAnswer looks only at whether something is there. That a value may be longer now, or another
// one, is not said: a caller has to do with the value that comes.
func checkGoneAnswer(is, was protoreflect.MethodDescriptor) ([]string, error) {
	var gone []string
	for one := range messages(is.Output(), was.Output()) {
		found, err := one.gone()
		if err != nil {
			return nil, err
		}
		for _, what := range found {
			gone = append(gone, "its answer always had "+one.path+what+", which may be missing now")
		}
	}
	return gone, nil
}

// message is one that a method takes or gives, at any depth, as it is and as it was.
type message struct {
	is, was protoreflect.MessageDescriptor
	// The fields that lead to it, each with a dot behind it.
	path string
}

// messages gives a message and what was in it before too, each once.
func messages(is, was protoreflect.MessageDescriptor) iter.Seq[message] {
	return func(yield func(message) bool) {
		seen := map[protoreflect.FullName]bool{is.FullName(): true}
		for left := []message{{is: is, was: was}}; len(left) > 0; left = left[1:] {
			if !yield(left[0]) {
				return
			}
			for now, then := range left[0].fields() {
				inner, before := one(now).message, one(then).message
				if inner == nil || before == nil || seen[inner.FullName()] {
					continue
				}
				seen[inner.FullName()] = true
				left = append(left, message{is: inner, was: before, path: left[0].path + string(now.Name()) + "."})
			}
		}
	}
}

// fields gives each field that was there before, as it is and as it was. Whether it is of the same
// kind is a question for the rules of buf.
func (m message) fields() iter.Seq2[protoreflect.FieldDescriptor, protoreflect.FieldDescriptor] {
	return func(yield func(is, was protoreflect.FieldDescriptor) bool) {
		for i := range m.is.Fields().Len() {
			is := m.is.Fields().Get(i)
			if was := m.was.Fields().ByNumber(is.Number()); was != nil && !yield(is, was) {
				return
			}
		}
	}
}

// narrower says what of a message was let through and may not be any longer.
func (m message) narrower() ([]string, error) {
	var all []string
	say := func(where protoreflect.Name, why ...string) {
		for _, why := range why {
			all = append(all, string(where)+": "+why)
		}
	}
	for i := range m.is.Fields().Len() {
		field := m.is.Fields().Get(i)
		now, then, err := both(protovalidate.ResolveFieldRules, field, m.was.Fields().ByNumber(field.Number()))
		if err != nil {
			return nil, err
		}
		if m.was.Fields().ByNumber(field.Number()) != nil {
			say(field.Name(), narrowerField(now, then)...)
			continue
		}
		// Whoever does not know the field does not send it.
		isLookedAt := (field.IsList() || field.IsMap()) && len(now.GetCel())+len(now.GetCelExpression()) > 0
		if isAlwaysThere(now) || isLookedAt && now.GetIgnore() == validate.Ignore_IGNORE_UNSPECIFIED {
			say(field.Name(), "it is new and has to be there")
		}
	}
	for i := range m.is.Oneofs().Len() {
		oneof := m.is.Oneofs().Get(i)
		now, then, err := both(protovalidate.ResolveOneofRules, oneof, m.was.Oneofs().ByName(oneof.Name()))
		if err != nil {
			return nil, err
		}
		say(oneof.Name(), narrower(now.ProtoReflect(), then.ProtoReflect())...)
	}
	now, then, err := both(protovalidate.ResolveMessageRules, m.is, m.was)
	if err != nil {
		return nil, err
	}
	say(m.is.Name(), narrower(now.ProtoReflect(), then.ProtoReflect())...)
	return all, nil
}

// gone says what a message always had, and may not have any longer.
func (m message) gone() ([]string, error) {
	var all []string
	for is, was := range m.fields() {
		now, then, err := both(protovalidate.ResolveFieldRules, is, was)
		if err != nil {
			return nil, err
		}
		if isAlwaysThere(then) && !isAlwaysThere(now) {
			all = append(all, string(is.Name()))
		}
	}
	for i := range m.is.Oneofs().Len() {
		oneof := m.is.Oneofs().Get(i)
		now, then, err := both(protovalidate.ResolveOneofRules, oneof, m.was.Oneofs().ByName(oneof.Name()))
		if err != nil {
			return nil, err
		}
		if then.GetRequired() && !now.GetRequired() {
			all = append(all, string(oneof.Name()))
		}
	}
	now, then, err := both(protovalidate.ResolveMessageRules, m.is, m.was)
	if err != nil {
		return nil, err
	}
	for _, one := range then.GetOneof() {
		isIt := func(other *validate.MessageOneofRule) bool {
			return other.GetRequired() && areIn(one.GetFields(), other.GetFields())
		}
		if one.GetRequired() && !slices.ContainsFunc(now.GetOneof(), isIt) {
			all = append(all, "one of "+strings.Join(one.GetFields(), ", "))
		}
	}
	return all, nil
}

// both gives the rules of something as they are and as they were: none when it was not there.
func both[Of comparable, Rules any](rules func(Of) (*Rules, error), is, was Of) (now, then *Rules, err error) {
	if now, err = rules(is); err != nil {
		return nil, nil, err
	}
	var nothing Of
	if was != nothing {
		then, err = rules(was)
	}
	return now, then, err
}

// isAlwaysThere says whether the limits of a field want it to be set. A list and a map that are not
// there are empty.
func isAlwaysThere(rules *validate.FieldRules) bool {
	if isIgnored(rules) {
		return false
	}
	isNeverEmpty := rules.GetRepeated().GetMinItems()+rules.GetMap().GetMinPairs() > 0
	return rules.GetRequired() || isNeverEmpty && rules.GetIgnore() == validate.Ignore_IGNORE_UNSPECIFIED
}
