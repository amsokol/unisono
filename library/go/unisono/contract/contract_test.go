package contract_test

import (
	"errors"
	"fmt"
	"net/http"
	"os/exec"
	"slices"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connectproto"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/amsokol/unisono/library/go/unisono/contract"
)

type takeCopy string

const (
	copies = "library.books.v1.CopiesService"

	bookNotFound takeCopy = "BOOK_NOT_FOUND"
	noCopyLeft   takeCopy = "NO_COPY_LEFT"
)

func (p takeCopy) with(err error) *connect.Error {
	return contract.WithProblem(err, copies, string(p))
}

func takeCopyOf(err error) takeCopy { return contract.ProblemOf(err, copies, bookNotFound, noCopyLeft) }

func isGone() *connect.Error { return connect.NewError(connect.CodeNotFound, "It is gone.") }

func TestAnErrorIsToldByItsNameAndItsService(t *testing.T) {
	t.Parallel()
	for _, one := range []takeCopy{bookNotFound, noCopyLeft} {
		err := one.with(isGone())
		if got := takeCopyOf(err); got != one {
			t.Errorf("%s is told as %q", one, got)
		}
		if got := takeCopyOf(fmt.Errorf("the desk: %w", err)); got != one {
			t.Errorf("%s inside of another error is told as %q", one, got)
		}
		if err.Code() != connect.CodeNotFound || err.Message() != "It is gone." {
			t.Errorf("%s has changed what the error says: %v", one, err)
		}
	}
	for what, err := range map[string]error{
		"a name that this program does not know": contract.WithProblem(isGone(), copies, "BOOK_IS_LENT"),
		"one of another service":                 contract.WithProblem(isGone(), "library.other.v1.OtherService", "NO_COPY_LEFT"),
		"one of no service":                      contract.WithProblem(isGone(), "", "NO_COPY_LEFT"),
		"one without a name":                     isGone(),
		"one that is not of Connect":             errors.New("NO_COPY_LEFT"),
		"none":                                   nil,
	} {
		if got := takeCopyOf(err); got != "" {
			t.Errorf("%s is told as %q", what, got)
		}
	}
}

// What stands beside the name, such as when to try again, stays.
func TestAnErrorHasTheLastNameThatItWasGiven(t *testing.T) {
	t.Parallel()
	other := detail(t, &errdetails.RetryInfo{})
	err := contract.WithProblem(isGone().WithDetail(other), "library.other.v1.OtherService", "BOOK_IS_LENT")
	err = noCopyLeft.with(bookNotFound.with(err))
	if got := takeCopyOf(err); got != noCopyLeft {
		t.Errorf("it is told as %q", got)
	}
	if got := kinds(err); len(got) != 2 || got["google.rpc.RetryInfo"] != 1 || got["google.rpc.ErrorInfo"] != 1 {
		t.Errorf("it has these details: %v", got)
	}
}

// The logic may give an error of a neighbour a name of its own. What the neighbour has told beside
// its words is for this program and not for whoever calls it.
func TestOfAnErrorOfANeighbourTheCodeAndTheWordsStay(t *testing.T) {
	t.Parallel()
	theirs := contract.WithProblem(isGone().WithDetail(detail(t, &errdetails.DebugInfo{})), "library.other.v1.OtherService", "BOOK_IS_LENT")
	// connect-go hands an error of a call over inside of another one.
	arrived := errors.Join(theirs.WithRemote())
	err := noCopyLeft.with(arrived)
	if err.IsRemote() {
		t.Error("connect-go gives on nothing of an error that is one of a neighbour")
	}
	if err.Code() != connect.CodeNotFound || err.Message() != "It is gone." || takeCopyOf(err) != noCopyLeft {
		t.Errorf("it says %v, and is told as %q", err, takeCopyOf(err))
	}
	if got := kinds(err); len(got) != 1 {
		t.Errorf("it has these details: %v", got)
	}
}

// Whoever gives a name to it has not said what kind of error it is, and what it says may be for nobody
// else, such as the address of a database.
func TestAnErrorThatIsNotOfConnect(t *testing.T) {
	t.Parallel()
	var missing *connect.Error
	for what, err := range map[string]error{
		"another": http.ErrBodyNotAllowed, "none": nil, "none that has a type": missing,
	} {
		if got := takeCopyOf(err); got != "" {
			t.Errorf("%s is told as %q", what, got)
		}
		named := noCopyLeft.with(err)
		if named.Code() != connect.CodeUnknown || named.Message() != "" || takeCopyOf(named) != noCopyLeft {
			t.Errorf("%s says %v with a name, and is told as %q", what, named, takeCopyOf(named))
		}
	}
	if !errors.Is(noCopyLeft.with(http.ErrBodyNotAllowed), http.ErrBodyNotAllowed) {
		t.Error("it is lost")
	}
}

// Whoever has put another name before the own one was the last to give it one.
func TestAnErrorWithTwoNames(t *testing.T) {
	t.Parallel()
	err := isGone().WithDetail(detail(t, &errdetails.ErrorInfo{Reason: "BOOK_IS_LENT", Domain: "library.other.v1.OtherService"}))
	err = err.WithDetail(detail(t, &errdetails.ErrorInfo{Reason: "NO_COPY_LEFT", Domain: copies}))
	if got := takeCopyOf(err); got != "" {
		t.Errorf("it is told as %q", got)
	}
}

// Whoever takes only the messages of a contract and a client gets this package too.
func TestItNeedsLittle(t *testing.T) {
	t.Parallel()
	said, err := exec.CommandContext(t.Context(), "go", "list", "-deps", ".").Output()
	if err != nil {
		t.Fatal(err)
	}
	for one := range strings.Lines(string(said)) {
		first, _, _ := strings.Cut(strings.TrimSpace(one), "/")
		if strings.Contains(first, ".") && !slices.ContainsFunc([]string{
			"connectrpc.com/connect/v2", "google.golang.org/protobuf/", "google.golang.org/genproto/googleapis/rpc/",
			"github.com/amsokol/unisono/library/go/unisono/contract",
			"github.com/amsokol/unisono/library/go/unisono/internal/problem",
		}, func(known string) bool { return strings.HasPrefix(one, known) }) {
			t.Errorf("it needs %s", one)
		}
	}
}

// It is what the code of a contract gives when it knows none.
func TestAnEmptyNameIsNone(t *testing.T) {
	t.Parallel()
	if got := kinds(takeCopy("").with(noCopyLeft.with(isGone()))); len(got) != 0 {
		t.Errorf("it has these details: %v", got)
	}
}

// The log still finds what an error came from, and nobody else does.
func TestTheCauseOfAnErrorStays(t *testing.T) {
	t.Parallel()
	for what, err := range map[string]*connect.Error{
		"an own one":         isGone().WithCause(http.ErrBodyNotAllowed),
		"one of a neighbour": isGone().WithCause(http.ErrBodyNotAllowed).WithRemote(),
	} {
		if !errors.Is(noCopyLeft.with(err), http.ErrBodyNotAllowed) {
			t.Errorf("%s has lost its cause", what)
		}
	}
}

// Over gRPC the type of a detail has an address before it, when whoever has written it says so.
func TestADetailWithAnAddress(t *testing.T) {
	t.Parallel()
	written := detail(t, &errdetails.ErrorInfo{Reason: "NO_COPY_LEFT", Domain: copies})
	written.Type = "type.googleapis.com/" + written.Type
	if got := takeCopyOf(isGone().WithDetail(written)); got != noCopyLeft {
		t.Errorf("it is told as %q", got)
	}
	if got := kinds(bookNotFound.with(isGone().WithDetail(written))); len(got) != 1 {
		t.Errorf("the name before stays beside the new one: %v", got)
	}
}

// A neighbour may be broken, or somebody else.
func TestADetailThatCannotBeRead(t *testing.T) {
	t.Parallel()
	broken := &connect.ErrorDetail{Type: "google.rpc.ErrorInfo", Value: []byte{0xff}}
	unknown := &connect.ErrorDetail{Type: "library.other.v1.Unknown", Value: []byte{0xff}}
	err := isGone().WithDetail(unknown).WithDetail(broken)
	if got := takeCopyOf(err); got != "" {
		t.Errorf("it is told as %q", got)
	}
	if got := takeCopyOf(noCopyLeft.with(err)); got != noCopyLeft {
		t.Errorf("with a name it is told as %q", got)
	}
}

func detail(t *testing.T, message proto.Message) *connect.ErrorDetail {
	t.Helper()
	written, err := connectproto.NewErrorDetail(message)
	if err != nil {
		t.Fatal(err)
	}
	return written
}

// kinds counts the details of an error by their types.
func kinds(err *connect.Error) map[protoreflect.FullName]int {
	all := map[protoreflect.FullName]int{}
	for _, one := range err.Details() {
		all[connectproto.ErrorDetailToAny(one).MessageName()]++
	}
	return all
}
