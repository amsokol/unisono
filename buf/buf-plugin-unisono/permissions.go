package main

import (
	"context"
	"fmt"

	"buf.build/go/bufplugin/check"
	"buf.build/go/protovalidate"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/protoc/options"
)

// checkPermissions looks at the methods of each contract together: whether a permission was forgotten shows only
// beside the others.
func checkPermissions(_ context.Context, answer check.ResponseWriter, request check.Request) error {
	contracts := map[protoreflect.FullName][]protoreflect.MethodDescriptor{}
	for _, file := range request.FileDescriptors() {
		if file.IsImport() {
			continue
		}
		services := file.ProtoreflectFileDescriptor().Services()
		for i := range services.Len() {
			methods := services.Get(i).Methods()
			for j := range methods.Len() {
				contract := methods.Get(j).ParentFile().Package()
				contracts[contract] = append(contracts[contract], methods.Get(j))
			}
		}
	}
	for _, methods := range contracts {
		isUsed := false
		for _, method := range methods {
			isUsed = isUsed || options.PermissionOf(method, options.ToCall) != nil ||
				options.PermissionOf(method, options.ToSee) != nil
		}
		if !isUsed {
			continue
		}
		for _, method := range methods {
			why, err := wrongPermission(method)
			if err != nil {
				return err
			}
			if why == "" {
				why = hiddenEnd(method)
			}
			if why != "" {
				answer.AddAnnotation(check.WithMessagef("Method %q %s.", method.Name(), why), check.WithDescriptor(method))
			}
		}
	}
	return nil
}

// wrongPermission gives the first thing that is wrong with what a method says, and "" when all is well.
func wrongPermission(method protoreflect.MethodDescriptor) (string, error) {
	toCall, toSee := options.PermissionOf(method, options.ToCall), options.PermissionOf(method, options.ToSee)
	isForAll := options.Number(method, options.Callers) == options.Anyone
	_, tellsEvent := options.EventOf(method)
	isListed := options.Number(method, options.Tool) != 0 || tellsEvent
	const unnamed = "names no permission: say needs, or needs_nothing = true, in (unisono.authz.v1.%s)"
	switch {
	case toCall == nil && !isForAll:
		return "does not say what whoever calls needs, and others of this contract do: set (unisono.authz.v1.to_call)", nil
	case toCall != nil && toCall.Needs == "" && !toCall.NeedsNothing:
		return fmt.Sprintf(unnamed, "to_call"), nil
	case toSee != nil && toSee.Needs == "" && !toSee.NeedsNothing:
		return fmt.Sprintf(unnamed, "to_see"), nil
	case isForAll && (toCall != nil && toCall.Needs != "" || toSee != nil && toSee.Needs != ""):
		return "needs a permission and lets everybody in: nobody is known there who could have one, " +
			"so say CALLERS_SIGNED_IN, or needs_nothing", nil
	case toSee != nil && !isListed:
		return "says who sees it, and is no tool and tells no event of MCP: nothing else stands in a list", nil
	case toCall == nil || toCall.On == nil:
		return "", nil
	case toCall.NeedsNothing:
		return "needs nothing, so it has no thing that a permission is about: leave on out", nil
	}
	why, err := wrongThing(method.Input(), toCall.On)
	if why == "" && err == nil && isListed && toSee == nil {
		why = "needs a permission on one thing, and a list is made before anybody has named one: " +
			"say who finds it there, in (unisono.authz.v1.to_see)"
	}
	return why, err
}

// hiddenEnd tells of a method whose work goes on in one that not everybody finds who finds the first: the description
// of the first names it all the same.
func hiddenEnd(method protoreflect.MethodDescriptor) string {
	next := options.Text(method, options.GoesOnIn)
	service, _ := method.Parent().(protoreflect.ServiceDescriptor)
	tells := service.Methods().ByName(protoreflect.Name(next))
	// Whether there is such a method, whoever writes the files looks.
	if tells == nil {
		return ""
	}
	finds := whoFinds(tells)
	if finds == "" || finds == whoFinds(method) {
		return ""
	}
	return fmt.Sprintf("goes on in %s, and whoever finds the one may not find the other, so their agent would never hear "+
		"how the work ends: let %s be found with the same permission, in (unisono.authz.v1.to_see), or by everybody", next, next)
}

// wrongThing tells why nobody could say of an input which thing the permission is about.
func wrongThing(input protoreflect.MessageDescriptor, thing *options.Thing) (string, error) {
	if thing.Type == "" {
		return "needs a permission on a thing and does not say of which kind it is: set type in on", nil
	}
	of := fmt.Sprintf("needs a permission on %q, ", thing.ID)
	field := input.Fields().ByName(protoreflect.Name(thing.ID))
	if field == nil {
		return of + "and its input has no field of this name", nil
	}
	if !isNumber(field) {
		return of + "which is no single text or whole number", nil
	}
	if choice := field.ContainingOneof(); choice != nil && !choice.IsSynthetic() {
		return of + "which another field can take the place of: take it out of its oneof", nil
	}
	rules, err := protovalidate.ResolveFieldRules(field)
	if err != nil {
		return "", err
	}
	if !isAlwaysThere(rules) {
		return of + "which may be left out: set required", nil
	}
	return "", nil
}

// isNumber tells whether a field can hold the number of a thing: `b-17` is one, and 17 too.
func isNumber(field protoreflect.FieldDescriptor) bool {
	if field.IsList() || field.IsMap() {
		return false
	}
	switch field.Kind() {
	case protoreflect.StringKind,
		protoreflect.Int32Kind, protoreflect.Sint32Kind, protoreflect.Sfixed32Kind,
		protoreflect.Int64Kind, protoreflect.Sint64Kind, protoreflect.Sfixed64Kind,
		protoreflect.Uint32Kind, protoreflect.Fixed32Kind,
		protoreflect.Uint64Kind, protoreflect.Fixed64Kind:
		return true
	case protoreflect.BoolKind, protoreflect.EnumKind, protoreflect.FloatKind, protoreflect.DoubleKind,
		protoreflect.BytesKind, protoreflect.MessageKind, protoreflect.GroupKind:
		return false
	default:
		return false
	}
}
