package unisono

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/protobuf/proto"

	problemv1 "github.com/amsokol/unisono/library/go/generated/unisono/problem/v1"
	"github.com/amsokol/unisono/library/go/unisono/internal/problem"
)

// problems lets only those names of errors out that the method declares, and says of which service they are,
// also when the logic has one from an extension.
//
// An error of a neighbour that the logic gives on goes out in other words: what it says and its details are
// for the program that has called the neighbour.
func (p *Program) problems(next connect.ServerFunc) connect.ServerFunc {
	return func(ctx context.Context, spec connect.Spec, stream connect.ServerStream) error {
		err := next(ctx, spec, stream)
		if err == nil {
			return nil
		}
		said, method := problem.Find(err), p.methods[spec.Procedure]
		place, info := problem.Info(said)
		line := slog.With("part", "unisono/problem", "method", method.Path)
		switch {
		case whyOver(ctx) != nil && isEnd(err, said):
			return over(ctx)
		case said == nil:
			// Only the log can say where to look.
			line.ErrorContext(ctx, "the logic gave an error that tells whoever calls nothing", "types", typesOf(err))
			return named(err)
		case said.IsRemote():
			line.With(unreached(err)...).ErrorContext(ctx, "the logic gave on an error of a neighbour",
				"code", said.Code().String(), "name", info.GetReason())
			return ofANeighbour(said.Code())
		case info == nil:
			return err
		}
		declared, _ := proto.GetExtension(method.options, problemv1.E_Problems).([]string)
		isOwn := info.GetDomain() == "" || info.GetDomain() == string(method.service)
		if !isOwn || !slices.Contains(declared, info.GetReason()) {
			line.ErrorContext(ctx, "the contract does not declare this problem",
				"name", info.GetReason(), "of", info.GetDomain())
			return connect.NewError(connect.CodeInternal, "The method failed in a way that its contract does not name.")
		}
		if info.GetDomain() != "" {
			return err
		}
		info.Domain = string(method.service)
		detail, broken := connectproto.NewErrorDetail(info)
		if broken != nil {
			// It was read from one, so it can be written.
			return broken
		}
		named := connect.NewError(said.Code(), said.Message()).WithCause(err)
		for at, one := range said.Details() {
			if at == place {
				one = detail
			}
			named = named.WithDetail(one)
		}
		return named
	}
}

// goesOut makes of an error of an extension what whoever calls hears of it, as [Program.problems] does with one of
// the logic. It may have come from the logic, and then this has been done.
func goesOut(ctx context.Context, path string, err error) error {
	if err == nil {
		return nil
	}
	said := problem.Find(err)
	switch {
	case whyOver(ctx) != nil && isEnd(err, said):
		return over(ctx)
	case said == nil:
		logPlain(ctx, path, err)
	case said.IsRemote():
		slog.With(unreached(err)...).ErrorContext(ctx, "an extension gave on an error of a neighbour",
			"part", "unisono/problem", "method", path, "code", said.Code().String(), "name", ProblemName(said))
		return ofANeighbour(said.Code())
	}
	return err
}

// unreached says, for the log, where the neighbour is that could not be asked, and why.
func unreached(err error) []any {
	if broken, is := errors.AsType[*brokenWay](err); is {
		return []any{"at", broken.at, "why", broken.why}
	}
	return nil
}

// logPlain says where to look: whoever calls hears nothing of an error that is not of Connect.
func logPlain(ctx context.Context, path string, err error) {
	slog.ErrorContext(ctx, "an extension gave an error that tells whoever calls nothing",
		"part", "unisono/problem", "method", path, "types", typesOf(err))
}

// ProblemName is the name of an error, whoever has given it, and "" when it has none: for an extension that
// writes the errors of all methods down. Whoever calls a neighbour asks the function that the contract has for
// the method, such as `booksv1.CopiesServiceTakeCopyProblemOf`.
//
// An extension gives an error of its own a name with [contract.WithProblem], and no service: it goes out from
// every method, as whose problem no contract has to declare it.
func ProblemName(err error) string {
	_, info := problem.Info(problem.Find(err))
	return info.GetReason()
}

// isEnd tells whether an error says no more than that its call is over: the logic has it from its context,
// or from a neighbour.
func isEnd(err error, said *connect.Error) bool {
	if said == nil {
		return errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded)
	}
	return said.IsRemote() && isOver(said.Code())
}

// ended is the error of a call that nobody waits for any more, or whose time is over: which of them, the error
// of its context says.
func ended(why error) *connect.Error {
	if errors.Is(why, context.DeadlineExceeded) {
		return connect.NewError(connect.CodeDeadlineExceeded, "The call took too long.").WithCause(why)
	}
	return connect.NewError(connect.CodeCanceled, "The call broke off.").WithCause(why)
}

// over is the error of a call whose context has ended.
func over(ctx context.Context) *connect.Error { return ended(whyOver(ctx)) }

// whyOver is why nobody waits for a call any more, and nil while somebody does. Whether its time is over it asks the
// clock: on a busy machine the timer of a context comes late. By then work would begin of which nobody hears any more, and
// net/http has taken a call that did not arrive in its time for one whose caller has gone.
func whyOver(ctx context.Context) error {
	if until, limited := ctx.Deadline(); limited && !time.Now().Before(until) {
		return context.DeadlineExceeded
	}
	return ctx.Err()
}

// typesOf gives those of an error and of all that it was made of. Its words may quote what a caller sent.
func typesOf(err error) string {
	types := fmt.Sprintf("%T", err)
	switch made := err.(type) { //nolint:errorlint // It goes through all of them itself.
	case interface{ Unwrap() []error }:
		for _, one := range made.Unwrap() {
			types += ", " + typesOf(one)
		}
	default:
		if one := errors.Unwrap(err); one != nil {
			types += ", " + typesOf(one)
		}
	}
	return types
}

// What whoever calls can do something with: ask again later, or give more time. Of all the others they hear
// the same.
var passed = map[connect.Code]string{
	connect.CodeUnavailable:      "Something that the method needs does not answer.",
	connect.CodeDeadlineExceeded: "Something that the method needs took too long.",
}

func ofANeighbour(code connect.Code) *connect.Error {
	if text, passes := passed[code]; passes {
		return connect.NewError(code, text)
	}
	return connect.NewError(connect.CodeInternal, "Something that the method needs failed.")
}
