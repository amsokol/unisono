package unisono

import "google.golang.org/protobuf/reflect/protoreflect"

// An Extension carries options of a contract out. Each one has a [BaseExtension] in it, which does nothing
// in all steps, so it writes only those that it needs, and one more in a later version breaks nobody.
//
// So far it takes options and looks at the methods at the start. What it does around a call comes next.
type Extension interface {
	// Options are those that it carries out, as the code of the options has them: `signinv1.E_Callers`.
	Options() []protoreflect.ExtensionType
	// Check looks at each method at the start, and can refuse it with what is wrong.
	Check(method *Method) error

	extension()
}

// BaseExtension does nothing in every step of an [Extension].
type BaseExtension struct{}

// Options names none.
func (BaseExtension) Options() []protoreflect.ExtensionType { return nil }

// Check lets every method pass.
func (BaseExtension) Check(*Method) error { return nil }

func (BaseExtension) extension() {}
