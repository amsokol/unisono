package telemetry_test

import (
	"context"
	"errors"
	"log/slog"
	"maps"
	"strings"
	"testing"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetrytest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

// publishes does so in each call, and its subscriber calls it again.
type publishes struct {
	booksv1.UnimplementedCopiesServiceHandler

	returned unisono.Publisher[*booksv1.ReturnedBook]
}

func (p publishes) ReturnCopy(ctx context.Context, request *booksv1.ReturnCopyRequest) (*booksv1.ReturnCopyResponse, error) {
	if request.GetId() != "again" {
		p.returned.Publish(ctx, booksv1.ReturnedBook_builder{EventId: new(request.GetId())}.Build())
	}
	return booksv1.ReturnCopyResponse_builder{Book: book("A title")}.Build(), nil
}

// What a subscriber does belongs to the call in which it was published, and to the chain of that one.
func TestWhatASubscriberDoesIsAStepInTheChainOfWhoeverHasPublished(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), unisono.LogCalls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	returned, err := program.Publisher[*booksv1.ReturnedBook]()
	if err != nil {
		t.Fatal(err)
	}
	shelf := component(t, program, func(server *connect.Server) {
		booksv1.RegisterCopiesServiceHandler(server, publishes{returned: returned})
	})
	copies := booksv1.NewCopiesServiceClient(program.Nearby(shelf))
	if err := program.Subscribe(program.Nearby(shelf), func(ctx context.Context, returned *booksv1.ReturnedBook) error {
		slog.WarnContext(ctx, returned.GetEventId())
		if returned.GetEventId() == "error" {
			return errors.New("a subscriber that broke")
		}
		_, err := copies.ReturnCopy(ctx, booksv1.ReturnCopyRequest_builder{Id: new("again")}.Build())
		return err
	}); err != nil {
		t.Fatal(err)
	}
	const method, data = "library.books.v1.CopiesService/ReturnCopy", "library.books.v1.ReturnedBook"
	const calls, answers, does = "test client " + method, "  test server " + method, "    test consumer process " + data
	for id, expected := range map[string][]string{"well": {calls, answers, does, "      " + calls, "      " + answers}, "error": {calls, answers, does + "!"}} {
		if _, err := copies.ReturnCopy(t.Context(), booksv1.ReturnCopyRequest_builder{Id: new(id)}.Build()); err != nil {
			t.Fatal(err)
		}
		if err := program.Delivered(t.Context()); err != nil {
			t.Fatal(err)
		}
		var line telemetrytest.Line
		seen.Until(t, func() bool {
			for _, one := range seen.Lines() {
				if one.Text == id {
					line = one
				}
			}
			return line.Text != ""
		})
		if line.Fields["messaging.destination.name"] != data || line.Fields["data"] != "" || line.Fields["method"] != "" {
			t.Errorf("%+v", line)
		}
		step := named(t, seen.expect(t, line.Chain, expected...), "process "+data)
		subscriber := step.Attributes["code.function.name"]
		delete(step.Attributes, "code.function.name")
		if id == "error" {
			if step.Attributes["error.type"] != "unknown" {
				t.Errorf("%+v", step)
			}
			delete(step.Attributes, "error.type")
		}
		if step.ID != line.Step || !strings.Contains(subscriber, "telemetry_test.TestWhatASubscriberDoes") || !maps.Equal(step.Attributes, map[string]string{
			"messaging.system.name": "unisono", "messaging.operation.name": "process", "messaging.operation.type": "process",
			"messaging.destination.name": data,
		}) {
			t.Errorf("%+v", step)
		}
	}
	if strings.Contains(seen.Raw(), "a subscriber that broke") {
		t.Error("the words of the error are there")
	}
}
