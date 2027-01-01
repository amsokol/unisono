// Package authz is the authorization: it says who may do what. The contract of a method names the permission that
// whoever calls needs, and the one that whoever gets to see the method in a list of MCP needs. Who has a permission,
// neither the contract says nor this package: it asks whoever decides, by the standard AuthZEN, or a function of the
// application.
//
// The extension carries out two options, `(unisono.authz.v1.to_call)` and `(unisono.authz.v1.to_see)`. It stands in the
// list of the program behind `auth`, which says who calls, and behind [unisono.InputCheck], so that nobody is asked about
// a thing whose number is wrong:
//
//	[]unisono.Extension{unisono.LogCalls(), signIn, unisono.InputCheck(), rights}
//
// No answer is a refusal, and nothing is kept: a permission that is taken away is gone with the next call.
package authz

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"strings"
	"sync"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/extensions/auth/go/auth"
	"github.com/amsokol/unisono/extensions/internal/go/question"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	authzv1 "github.com/amsokol/unisono/library/go/generated/unisono/authz/v1"
	mcpv1 "github.com/amsokol/unisono/library/go/generated/unisono/mcp/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// A Thing is what a permission is about, such as the book `b-17`.
type Thing struct {
	// Type is its kind, as the contract names it, and ID its number.
	Type, ID string
}

// A Question is what is asked of whoever decides.
type Question struct {
	// Caller is who calls, or who wants a list. Nobody may change it.
	Caller *auth.Caller
	// Permission is the one that the contract names, such as `loans.lend`.
	Permission string
	// On is the one thing that it is about, and empty when it is one for everything.
	On Thing
	// IsToSee tells that the caller wants to know what there is, and not to call it. A contract may name the same
	// permission for both.
	IsToSee bool
}

// Authz is the extension.
type Authz struct {
	unisono.BaseExtension

	// decide answers these questions in their order. They come from one caller, and more than one is only asked for a
	// list, about everything.
	decide func(ctx context.Context, questions []Question) ([]decision, error)

	mu sync.Mutex
	// contracts are those whose methods have been looked at, by their packages.
	contracts map[string]*sayings
}

// A decision is what somebody has said to a question.
type decision struct {
	isYes bool
	// why is for the log, and empty when nothing was said.
	why string
}

func newAuthz(decide func(context.Context, []Question) ([]decision, error)) *Authz {
	return &Authz{decide: decide, contracts: map[string]*sayings{}}
}

// New asks at the address of the settings, by AuthZEN 1.0. It need not be there yet. It gives an error when the settings
// cannot be used.
func New(settings Settings) (*Authz, error) {
	service, err := newService(settings)
	if err != nil {
		return nil, err
	}
	return newAuthz(service.decide), nil
}

// By asks this function in place of a service. It says whether the caller may, and an error when it cannot say so: then
// the call is refused as one that may be tried again. It is asked for each call, and for a list once for each permission
// that the methods in it name, one after the other. After 3 seconds its context ends, and whatever it says then is no
// answer. Go stops no goroutine, so it has to look at that context, or the call waits for it.
func By(mayThey func(ctx context.Context, question *Question) (bool, error)) *Authz {
	return newAuthz(func(ctx context.Context, questions []Question) ([]decision, error) {
		decisions := make([]decision, 0, len(questions))
		for _, one := range questions {
			isYes, err := inTime(ctx, mayThey, &one)
			if err != nil {
				return nil, err
			}
			decisions = append(decisions, decision{isYes: isYes})
		}
		return decisions, nil
	})
}

func inTime(ctx context.Context, mayThey func(context.Context, *Question) (bool, error), one *Question) (bool, error) {
	within, stop := context.WithTimeout(ctx, question.Longest)
	defer stop()
	isYes, err := mayThey(within, one)
	if within.Err() != nil {
		return false, errors.New("the function of the application took too long")
	}
	return isYes, err
}

// Options names the two that it carries out.
func (*Authz) Options() []protoreflect.ExtensionType {
	return []protoreflect.ExtensionType{authzv1.E_ToCall, authzv1.E_ToSee}
}

func toCall(method *unisono.Method) *authzv1.ToCall {
	said, _ := proto.GetExtension(method.Options(), authzv1.E_ToCall).(*authzv1.ToCall)
	return said
}

func toSee(method *unisono.Method) *authzv1.ToSee {
	said, _ := proto.GetExtension(method.Options(), authzv1.E_ToSee).(*authzv1.ToSee)
	return said
}

// InterceptHead asks for a permission that is one for everything, before the call is read.
func (a *Authz) InterceptHead(ctx context.Context, call *unisono.Call) (context.Context, error) {
	if call.Method == nil {
		return ctx, nil
	}
	needs := toCall(call.Method)
	if needs.GetNeeds() == "" || needs.HasOn() {
		return ctx, nil
	}
	return ctx, a.mayCall(ctx, call, needs.GetNeeds(), Thing{})
}

// InterceptUnary asks for a permission on one thing, which the input names.
func (a *Authz) InterceptUnary(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	needs := toCall(call.Method)
	if needs.GetNeeds() == "" || !needs.HasOn() {
		return next(ctx, request)
	}
	id := numberIn(request.ProtoReflect(), needs.GetOn().GetId())
	if id == "" {
		// Whoever decides could take a question without it for one about everything.
		return nil, refuse(ctx, call, needs.GetNeeds(), "the input does not say in "+needs.GetOn().GetId()+" what it is about")
	}
	if err := a.mayCall(ctx, call, needs.GetNeeds(), Thing{Type: needs.GetOn().GetType(), ID: id}); err != nil {
		return nil, err
	}
	return next(ctx, request)
}

// numberIn gives the number of the thing that stands in this field, and "" when none does.
func numberIn(input protoreflect.Message, name string) string {
	field := input.Descriptor().Fields().ByName(protoreflect.Name(name))
	if !isNumber(field) || !input.Has(field) {
		return ""
	}
	return input.Get(field).String()
}

// isNumber tells whether a field can hold the number of a thing: `b-17` is one, and 17 too.
func isNumber(field protoreflect.FieldDescriptor) bool {
	if field == nil || field.IsList() || field.IsMap() {
		return false
	}
	// Of a oneof the logic has only the one that was set, and it may be another.
	if choice := field.ContainingOneof(); choice != nil && !choice.IsSynthetic() {
		return false
	}
	return slices.Contains([]protoreflect.Kind{
		protoreflect.StringKind,
		protoreflect.Int32Kind, protoreflect.Sint32Kind, protoreflect.Sfixed32Kind,
		protoreflect.Int64Kind, protoreflect.Sint64Kind, protoreflect.Sfixed64Kind,
		protoreflect.Uint32Kind, protoreflect.Fixed32Kind,
		protoreflect.Uint64Kind, protoreflect.Fixed64Kind,
	}, field.Kind())
}

func (a *Authz) mayCall(ctx context.Context, call *unisono.Call, permission string, on Thing) error {
	caller, err := auth.CallerOf(ctx)
	if err != nil {
		slog.ErrorContext(ctx, "nobody is known who could have a permission: the extension auth stands before authz",
			"part", part, "method", call.Path, "permission", permission)
		return err
	}
	said, err := a.ask(ctx, []Question{{Caller: caller, Permission: permission, On: on}})
	if err != nil {
		return nobodySays(ctx, err, "Nobody can say now whether whoever calls may do this, so nothing was done. Try again later.",
			"method", call.Path, "permission", permission)
	}
	if !said[0].isYes {
		return refuse(ctx, call, permission, said[0].why)
	}
	return nil
}

// ask holds whoever decides to one answer for each question.
func (a *Authz) ask(ctx context.Context, questions []Question) ([]decision, error) {
	said, err := a.decide(ctx, questions)
	if err == nil && len(said) != len(questions) {
		err = fmt.Errorf("to %d questions came %d answers", len(questions), len(said))
	}
	return said, err
}

const part = "unisono/authz"

// refuse tells the caller only that they may not. Why is in the log, in the words of whoever decides: this adds nothing of
// what was sent.
func refuse(ctx context.Context, call *unisono.Call, permission, why string) error {
	slog.InfoContext(ctx, "refused", "part", part, "method", call.Path, "permission", permission, "why", why)
	return connect.NewError(connect.CodePermissionDenied, "Whoever calls may not do this.")
}

func nobodySays(ctx context.Context, why error, told string, about ...any) error {
	// Whoever has hung up is not refused, and nothing is wrong with whoever decides.
	if ctx.Err() != nil {
		return ctx.Err()
	}
	slog.WarnContext(ctx, "nobody can say who may do this", append([]any{"part", part}, append(about, "why", why)...)...)
	return connect.NewError(connect.CodeUnavailable, told)
}

// VisibleInMCP leaves out what the caller has no permission to see. Who is not known has none, and sees what needs
// none.
func (a *Authz) VisibleInMCP(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
	caller, unknown := auth.CallerOf(ctx)
	var questions []Question
	for _, method := range methods {
		permission := permissionToSee(method)
		isAsked := slices.ContainsFunc(questions, func(asked Question) bool { return asked.Permission == permission })
		if unknown == nil && permission != "" && !isAsked {
			questions = append(questions, Question{Caller: caller, Permission: permission, IsToSee: true})
		}
	}
	has := map[string]bool{"": true}
	if len(questions) > 0 {
		said, err := a.ask(ctx, questions)
		if err != nil {
			names := make([]string, 0, len(questions))
			for _, asked := range questions {
				names = append(names, asked.Permission)
			}
			return nil, nobodySays(ctx, err, "Nobody can say now what whoever asks may see. Try again later.",
				"permission", strings.Join(names, " "))
		}
		for place, asked := range questions {
			has[asked.Permission] = said[place].isYes
			if why := said[place].why; why != "" && !said[place].isYes {
				// Else nobody could find out why an agent lacks a tool.
				slog.InfoContext(ctx, "not shown", "part", part, "permission", asked.Permission, "why", why)
			}
		}
	}
	return slices.DeleteFunc(methods, func(method *unisono.Method) bool { return !has[permissionToSee(method)] }), nil
}

// permissionToSee names the one that a method needs in a list, and "" when it needs none.
func permissionToSee(method *unisono.Method) string {
	if said := toSee(method); said != nil {
		return said.GetNeeds()
	}
	return toCall(method).GetNeeds()
}

// sayings are what the methods of one contract say, by the path of the first one of each kind.
type sayings struct{ speaks, isSilent string }

// Check refuses a method whose contract could mean more than one thing, and one that says nothing where another one of
// its contract names what it needs: it may have been forgotten.
func (a *Authz) Check(method *unisono.Method) error {
	call, see := toCall(method), toSee(method)
	callers, _ := proto.GetExtension(method.Options(), authv1.E_Callers).(authv1.Callers)
	isForAll := callers == authv1.Callers_CALLERS_ANYONE
	switch {
	case call != nil && call.GetNeeds() == "" && !call.GetNeedsNothing():
		return errors.New("it names no permission: (unisono.authz.v1.to_call)")
	case see != nil && see.GetNeeds() == "" && !see.GetNeedsNothing():
		return errors.New("it names no permission: (unisono.authz.v1.to_see)")
	case isForAll && (call.GetNeeds() != "" || see.GetNeeds() != ""):
		return errors.New("it needs a permission and lets everybody in, also who has none")
	case call == nil && see != nil && !isForAll:
		return errors.New("it says who sees it, and not what whoever calls needs: (unisono.authz.v1.to_call)")
	case call.HasOn():
		if err := wrongThing(method, call); err != nil {
			return err
		}
	}
	// Nobody is asked who calls it, so nothing was forgotten.
	if call == nil && see == nil && isForAll {
		return nil
	}
	return a.besideOthers(method.Path, call != nil || see != nil)
}

func wrongThing(method *unisono.Method, call *authzv1.ToCall) error {
	field := method.Input().Fields().ByName(protoreflect.Name(call.GetOn().GetId()))
	switch {
	case call.GetNeedsNothing():
		return errors.New("it needs nothing, and says on what: (unisono.authz.v1.to_call)")
	case call.GetOn().GetType() == "":
		return errors.New("it needs a permission on a thing and does not say of which kind it is")
	case !isNumber(field):
		return fmt.Errorf("it needs a permission on %q, and its input has no such text or whole number that always counts", call.GetOn().GetId())
	case isListed(method) && toSee(method) == nil:
		return errors.New("it needs a permission on one thing, and does not say who sees it: (unisono.authz.v1.to_see)")
	}
	return nil
}

// isListed tells whether it stands in a list of MCP.
func isListed(method *unisono.Method) bool {
	return proto.GetExtension(method.Options(), mcpv1.E_Tool) == true || proto.GetExtension(method.Options(), mcpv1.E_Event) == true
}

func (a *Authz) besideOthers(path string, speaks bool) error {
	service, _, _ := strings.Cut(strings.TrimPrefix(path, "/"), "/")
	contract := service[:max(strings.LastIndex(service, "."), 0)]
	a.mu.Lock()
	defer a.mu.Unlock()
	others := a.contracts[contract]
	if others == nil {
		others = &sayings{}
		a.contracts[contract] = others
	}
	switch {
	case speaks && others.isSilent != "":
		return fmt.Errorf("it says what whoever calls needs, and %s does not: (unisono.authz.v1.to_call)", others.isSilent)
	case !speaks && others.speaks != "":
		return fmt.Errorf("it does not say what whoever calls needs, and %s does: (unisono.authz.v1.to_call)", others.speaks)
	case speaks:
		others.speaks = path
	default:
		others.isSilent = path
	}
	return nil
}
