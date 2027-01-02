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

// publishes does so in each call.
type publishes struct {
	logic

	returned unisono.Publisher[*booksv1.ReturnedBook]
}

func (p publishes) ReturnCopy(_ context.Context, request *booksv1.ReturnCopyRequest) (*booksv1.ReturnCopyResponse, error) {
	p.returned.Publish(booksv1.ReturnedBook_builder{EventId: new(request.GetId())}.Build())
	return booksv1.ReturnCopyResponse_builder{Book: book("A title")}.Build(), nil
}

func (p publishes) WatchReturns(ctx context.Context, _ *booksv1.WatchReturnsRequest, to booksv1.BooksServiceWatchReturnsServerStream) error {
	for returned := range p.returned.All(ctx) {
		if err := to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build()); err != nil {
			return err
		}
	}
	return nil
}

// A message comes over a stream that lasts for days, so what a subscriber does with it belongs to none of its steps.
func TestWhatASubscriberDoesBeginsAChain(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), unisono.LogCalls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	shelf := publishes{returned: program.Publisher[*booksv1.ReturnedBook]()}
	all := program.Nearby(component(t, program, func(server *connect.Server) {
		booksv1.RegisterCopiesServiceHandler(server, shelf)
		booksv1.RegisterBooksServiceHandler(server, shelf)
	}))
	copies, books := booksv1.NewCopiesServiceClient(all), booksv1.NewBooksServiceClient(all)
	if err := program.Subscribe(t.Context(), books.WatchReturns, &booksv1.WatchReturnsRequest{}, func(ctx context.Context, one *booksv1.WatchReturnsResponse) error {
		slog.WarnContext(ctx, one.GetReturned().GetEventId())
		if one.GetReturned().GetEventId() == "error" {
			return errors.New("a subscriber that broke")
		}
		_, err := books.FindBooks(ctx, &booksv1.FindBooksRequest{})
		return err
	}); err != nil {
		t.Fatal(err)
	}
	const method, data = "library.books.v1.BooksService/FindBooks", "library.books.v1.WatchReturnsResponse"
	const does = "test consumer process " + data
	for id, expected := range map[string][]string{"well": {does, "  test client " + method, "    test server " + method}, "error": {does + "!"}} {
		if _, err := copies.ReturnCopy(t.Context(), booksv1.ReturnCopyRequest_builder{Id: new(id)}.Build()); err != nil {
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
