// The rules of the framework for contracts. `buf lint` runs them beside its own.
package main

import (
	"context"

	"buf.build/go/bufplugin/check"
	"buf.build/go/bufplugin/check/checkutil"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/protoc/options"
	"github.com/amsokol/unisono/protoc/version"
)

func main() {
	version.Answer()
	check.Main(rules)
}

var rules = &check.Spec{Rules: append(lintRules, breakingRules...), Categories: []*check.CategorySpec{breaking}}

var lintRules = []*check.RuleSpec{
	{
		ID:      "UNISONO_CALLERS",
		Default: true,
		Purpose: "Checks that every method says who may call it.",
		Type:    check.RuleTypeLint,
		Handler: checkutil.NewMethodRuleHandler(checkCallers, checkutil.WithoutImports()),
	},
	{
		ID:      "UNISONO_INPUT_LIMITS",
		Default: true,
		Purpose: "Checks that whatever a caller sends has a longest length, so that nobody fills the memory.",
		Type:    check.RuleTypeLint,
		Handler: check.RuleHandlerFunc(checkInputLimits),
	},
	{
		ID:      "UNISONO_PERMISSIONS",
		Default: true,
		Purpose: "Checks that a method says which permission it needs when others do, and that somebody can be asked for it.",
		Type:    check.RuleTypeLint,
		Handler: check.RuleHandlerFunc(checkPermissions),
	},
	{
		ID:      "UNISONO_PRESENCE",
		Default: true,
		Purpose: "Checks that a field knows whether it was set, so that a zero is sent and not left out.",
		Type:    check.RuleTypeLint,
		Handler: checkutil.NewFieldRuleHandler(checkPresence, checkutil.WithoutImports()),
	},
}

func checkCallers(
	_ context.Context, answer check.ResponseWriter, _ check.Request, method protoreflect.MethodDescriptor,
) error {
	if options.Number(method, options.Callers) == 0 {
		answer.AddAnnotation(
			check.WithMessagef("Method %q does not say who may call it: set (unisono.auth.v1.callers).", method.Name()),
			check.WithDescriptor(method),
		)
	}
	return nil
}

func checkPresence(
	_ context.Context, answer check.ResponseWriter, _ check.Request, field protoreflect.FieldDescriptor,
) error {
	if !field.HasPresence() && !field.IsList() && !field.IsMap() && !field.ContainingMessage().IsMapEntry() {
		answer.AddAnnotation(
			check.WithMessagef("Field %q does not know whether it was set, so JSON leaves its zero out: "+
				"take the default of edition 2024.", field.Name()),
			check.WithDescriptor(field),
		)
	}
	return nil
}
