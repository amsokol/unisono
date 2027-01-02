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
// No answer is a refusal. Whoever decides is asked once for a call from outside, and what they say goes along with it from
// component to component inside of this program. It is kept no longer than that: a permission that is taken away is gone
// with the next call.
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

// A Question is what is asked of whoever decides: which of these permissions whoever calls has.
type Question struct {
	// Caller is who calls, or who wants a list. Nobody may change it.
	Caller *auth.Caller
	// Permissions are those that the contracts name, such as `loans.lend`, each once.
	Permissions []string
	// On is the one thing that the permission is about, and then there is one. It is empty when they are for everything.
	On Thing
	// Within is what the answer depends on besides the caller, such as for which of several libraries the call is, as the
	// function says it that [By] was given.
	Within string
	// IsToSee tells that the caller wants to know what there is, and not to call it. A contract may name the same
	// permission for both.
	IsToSee bool
}

// Authz is the extension.
type Authz struct {
	unisono.BaseExtension

	// decide says which of the permissions in this question there are, and at least of those that are needed now. Of one
	// that it does not name it says nothing.
	decide func(ctx context.Context, asked *Question, needed []string) (map[string]decision, error)
	within func(ctx context.Context) string

	mu sync.Mutex
	// contracts are those whose methods have been looked at, by their packages.
	contracts map[string]*sayings
	// needs are the methods that need a permission for everything.
	needs []*unisono.Method
}

// A decision is what somebody has said of one permission.
type decision struct {
	isYes bool
	// isNone tells that they could not say it of this one.
	isNone bool
	// why is for the log, and empty when nothing was said.
	why string
}

func newAuthz(within func(context.Context) string, decide func(context.Context, *Question, []string) (map[string]decision, error)) *Authz {
	return &Authz{within: within, decide: decide, contracts: map[string]*sayings{}}
}

// New asks at the address of the settings, by AuthZEN 1.0. It need not be there yet. It gives an error when the settings
// cannot be used.
func New(settings Settings) (*Authz, error) {
	service, err := newService(settings)
	if err != nil {
		return nil, err
	}
	return newAuthz(CallerAlone, service.decide), nil
}

// By asks this function in place of a service. It gives the names of those permissions in the question that the caller has,
// and an error when it cannot say so: then the call is refused as one that may be tried again. One that it does not give is
// a refusal, also when it does not know it.
//
// It is asked once for a call, for all permissions for everything that the contracts of this program name, and its answer
// holds for the components behind it too. So the answer may depend only on what stands in the question. Who calls does;
// what else it depends on, such as for which of several libraries the call is, the first function says, and it gets the
// context of the call. When there is nothing else, that is [CallerAlone].
//
// For a permission on one thing, and for a list of MCP, it is asked by itself. It may call a component of this program, and
// is asked then for the one permission that the method there needs: that one it has to know without calling the same method.
// With its context it calls in the name of whoever calls, or in that of the program with own.During of an [auth.OwnToken].
//
// After 3 seconds its context ends, and whatever it says then is no answer. Go stops no goroutine, so it has to look at that
// context, or the call waits for it.
func By(within func(ctx context.Context) string, has func(ctx context.Context, asked *Question) ([]string, error)) *Authz {
	return newAuthz(within, func(ctx context.Context, asked *Question, _ []string) (map[string]decision, error) {
		own := *asked
		// It may take out of them what the caller has not.
		own.Permissions = slices.Clone(asked.Permissions)
		names, err := inTime(ctx, has, &own)
		if err != nil {
			return nil, err
		}
		said := make(map[string]decision, len(asked.Permissions))
		for _, one := range asked.Permissions {
			said[one] = decision{isYes: slices.Contains(names, one)}
		}
		return said, nil
	})
}

// CallerAlone says to [By] that who has a permission depends on who calls, and on nothing else that the function learns
// from its context.
func CallerAlone(context.Context) string { return "" }

func inTime(ctx context.Context, has func(context.Context, *Question) ([]string, error), asked *Question) ([]string, error) {
	within, stop := context.WithTimeout(ctx, question.Longest)
	defer stop()
	names, err := has(within, asked)
	if within.Err() != nil {
		return nil, errors.New("the function of the application took too long")
	}
	return names, err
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
	pass := a.passOf(ctx, call)
	ctx = context.WithValue(ctx, passKey{}, pass)
	needs := toCall(call.Method)
	if needs.GetNeeds() == "" || needs.HasOn() {
		return ctx, nil
	}
	if pass == nil {
		return ctx, nobodyIsKnown(ctx, call, needs.GetNeeds())
	}
	said, err := pass.says(ctx, needs.GetNeeds())
	return ctx, told(ctx, call, needs.GetNeeds(), said, err)
}

// InterceptUnary asks for a permission on one thing, which the input names, and ends the pass with the work. That of a
// method that streams is over when it has begun, and what it calls later asks anew: it may go on for days.
func (a *Authz) InterceptUnary(ctx context.Context, call *unisono.Call, request proto.Message, next unisono.Next) (proto.Message, error) {
	if pass := passIn(ctx); pass != nil && pass.begun == call {
		defer pass.ends()
	}
	needs := toCall(call.Method)
	if needs.GetNeeds() == "" || !needs.HasOn() {
		return next(ctx, request)
	}
	caller, err := auth.CallerOf(ctx)
	if err != nil {
		return nil, nobodyIsKnown(ctx, call, needs.GetNeeds())
	}
	id := numberIn(request.ProtoReflect(), needs.GetOn().GetId())
	if id == "" {
		// Whoever decides could take a question without it for one about everything.
		return nil, refuse(ctx, call, needs.GetNeeds(), "the input does not say in "+needs.GetOn().GetId()+" what it is about")
	}
	said, err := a.ask(ctx, &Question{
		Caller: caller, Permissions: []string{needs.GetNeeds()}, On: Thing{Type: needs.GetOn().GetType(), ID: id}, Within: a.within(ctx),
	}, needs.GetNeeds())
	if err := told(ctx, call, needs.GetNeeds(), said[needs.GetNeeds()], err); err != nil {
		return nil, err
	}
	return next(ctx, request)
}

// FollowOut hands the pass over to a neighbour in this program.
func (*Authz) FollowOut(ctx context.Context, call *unisono.Outgoing) (context.Context, func(unisono.End)) {
	if isAsking(ctx) {
		call.HandOver(asksKey{}, true)
	} else if pass := passIn(ctx); pass != nil {
		call.HandOver(passKey{}, pass)
	}
	return ctx, nil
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

// named are the permissions for everything that the methods of this program name, in an order and each once.
func (a *Authz) named() []string {
	a.mu.Lock()
	defer a.mu.Unlock()
	names := make([]string, 0, len(a.needs))
	for _, method := range a.needs {
		if method.IsHere() {
			names = append(names, toCall(method).GetNeeds())
		}
	}
	slices.Sort(names)
	return slices.Compact(names)
}

// ask gets an answer for each permission that is needed now.
func (a *Authz) ask(ctx context.Context, asked *Question, needed ...string) (map[string]decision, error) {
	said, err := a.decide(context.WithValue(ctx, asksKey{}, true), asked, needed)
	if err != nil {
		return nil, err
	}
	for _, one := range needed {
		if _, has := said[one]; !has {
			return nil, fmt.Errorf("nothing was said of %s", one)
		}
	}
	return said, nil
}

func nobodyIsKnown(ctx context.Context, call *unisono.Call, permission string) error {
	slog.ErrorContext(ctx, "nobody is known who could have a permission: the extension auth stands before authz",
		"part", part, "method", call.Path, "permission", permission)
	_, err := auth.CallerOf(ctx)
	return err
}

// told is what the caller hears of a decision.
func told(ctx context.Context, call *unisono.Call, permission string, said decision, err error) error {
	if err == nil && said.isNone {
		err = errors.New(said.why)
	}
	if err != nil {
		return nobodySays(ctx, err, "Nobody can say now whether whoever calls may do this, so nothing was done. Try again later.",
			"method", call.Path, "permission", permission)
	}
	if !said.isYes {
		return refuse(ctx, call, permission, said.why)
	}
	return nil
}

const part = "unisono/authz"

// whoCalls names the caller in a line of the log: the person and the program that they use, and nothing else of the token.
func whoCalls(ctx context.Context) slog.Attr {
	caller, _ := auth.CallerOf(ctx)
	return slog.Any("caller", caller)
}

// refuse tells the caller only that they may not. Why is in the log, in the words of whoever decides: this adds nothing of
// what was sent.
func refuse(ctx context.Context, call *unisono.Call, permission, why string) error {
	slog.InfoContext(ctx, "refused", "part", part, "method", call.Path, "permission", permission, whoCalls(ctx), "why", why)
	return connect.NewError(connect.CodePermissionDenied, "Whoever calls may not do this.")
}

func nobodySays(ctx context.Context, why error, told string, about ...any) error {
	// Whoever has hung up is not refused, and nothing is wrong with whoever decides.
	if ctx.Err() != nil {
		return ctx.Err()
	}
	slog.WarnContext(ctx, "nobody can say who may do this", append([]any{"part", part}, append(about, whoCalls(ctx), "why", why)...)...)
	return connect.NewError(connect.CodeUnavailable, told)
}

// VisibleInMCP leaves out what the caller has no permission to see. Who is not known has none, and sees what needs
// none.
func (a *Authz) VisibleInMCP(ctx context.Context, methods []*unisono.Method) ([]*unisono.Method, error) {
	var names []string
	for _, method := range methods {
		if name := permissionToSee(method); name != "" && !slices.Contains(names, name) {
			names = append(names, name)
		}
	}
	has := map[string]bool{"": true}
	if caller, unknown := auth.CallerOf(ctx); unknown == nil && len(names) > 0 {
		said, err := a.ask(ctx, &Question{Caller: caller, Permissions: names, Within: a.within(ctx), IsToSee: true}, names...)
		if err == nil && !slices.ContainsFunc(names, func(name string) bool { return !said[name].isNone }) {
			err = errors.New(said[names[0]].why)
		}
		if err != nil {
			return nil, nobodySays(ctx, err, "Nobody can say now what whoever asks may see. Try again later.",
				"permission", strings.Join(names, " "))
		}
		for _, name := range names {
			has[name] = said[name].isYes
			if why := said[name].why; why != "" && !said[name].isYes {
				// Else nobody could find out why an agent lacks a tool.
				slog.InfoContext(ctx, "not shown", "part", part, "permission", name, whoCalls(ctx), "why", why)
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
	if call.GetNeeds() != "" && !call.HasOn() {
		a.mu.Lock()
		a.needs = append(a.needs, method)
		a.mu.Unlock()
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
	return proto.GetExtension(method.Options(), mcpv1.E_Tool) == true || proto.HasExtension(method.Options(), mcpv1.E_Event)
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
