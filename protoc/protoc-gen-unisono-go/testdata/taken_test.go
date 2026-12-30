// Package testdata takes the contracts of protos/, as a program does. The code of them is made and
// laid beside it by the test of the plugin alone.
package testdata

import (
	"cmp"
	_ "embed"
	"fmt"
	"slices"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"

	"github.com/amsokol/unisono/library/go/unisono/contract"
	deskv1 "github.com/amsokol/unisono/protoc/protoc-gen-unisono-go/testdata/generated/library/desk/v1"
	shelvesv1 "github.com/amsokol/unisono/protoc/protoc-gen-unisono-go/testdata/generated/library/shelves/v1"
)

var (
	//go:embed generated/desk.mcp.json
	desk string
	//go:embed generated/shelves.mcp.json
	shelves string
)

func TestWhatAProgramTakesAContractBy(t *testing.T) {
	for tools, taken := range map[string]contract.Contract{
		desk: deskv1.UnisonoContract(), shelves: shelvesv1.UnisonoContract(),
	} {
		if len(taken.Files) != 1 || taken.Files[0] == nil || taken.Files[0].Services().Len() != 1 {
			t.Fatalf("its files are %v", taken.Files)
		}
		in := taken.Files[0].Package()
		if taken.Tools != tools {
			t.Errorf("%s: what an agent is told is not what stands in the file for it:\n%s", in, taken.Tools)
		}
		method := contract.Option{Of: "google.protobuf.MethodOptions", Number: 50120, Name: "unisono.problem.v1.problems"}
		field := contract.Option{Of: "google.protobuf.FieldOptions", Number: 1159, Name: "buf.validate.field"}
		for _, option := range []contract.Option{method, field} {
			if !slices.Contains(taken.Options, option) {
				t.Errorf("%s: %v is not among %v", in, option, taken.Options)
			}
		}
		for _, option := range taken.Options {
			if of := string(option.Of); !strings.HasPrefix(of, "google.protobuf.") || !strings.HasSuffix(of, "Options") {
				t.Errorf("%s: %v is no option", in, option)
			}
		}
		if !slices.IsSortedFunc(taken.Options, func(a, b contract.Option) int {
			return cmp.Or(cmp.Compare(a.Of, b.Of), cmp.Compare(a.Number, b.Number))
		}) {
			t.Errorf("%s: another day they stand in another order: %v", in, taken.Options)
		}
	}
}

func TestAnOptionInsideOfAMessage(t *testing.T) {
	quiet := contract.Option{Of: "google.protobuf.MethodOptions", Number: 50300, Name: "library.desk.v1.Marks.quiet"}
	if taken := deskv1.UnisonoContract(); !slices.Contains(taken.Options, quiet) {
		t.Errorf("%v is not among %v", quiet, taken.Options)
	}
}

func TestTheErrorsOfAMethod(t *testing.T) {
	isGone := connect.NewError(connect.CodeNotFound, "It is gone.")
	err := fmt.Errorf("the desk: %w", deskv1.HTTPDeskAskNowProblem_DESK_404.With(isGone))
	switch deskv1.HTTPDeskAskNowProblemOf(err) {
	case deskv1.HTTPDeskAskNowProblem_DESK_404:
	case deskv1.HTTPDeskAskNowProblem_BOOK_NOT_FOUND:
		t.Error("it is told as another one")
	default:
		t.Error("it is not told")
	}
	// Both contracts have an error of this name.
	err = deskv1.HTTPDeskAskNowProblem_BOOK_NOT_FOUND.With(isGone)
	if other := shelvesv1.ShelvesServiceFindPlaceProblemOf(err); other != "" {
		t.Errorf("one of the desk is told as %s of the shelves", other)
	}
}
