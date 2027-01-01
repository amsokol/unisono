package telemetry_test

import (
	"context"
	"errors"
	"log/slog"
	"maps"
	"strings"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/reflect/protoreflect"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	journalv1 "github.com/amsokol/unisono/example/journal/go/generated/library/journal/v1"
	"github.com/amsokol/unisono/extensions/telemetry/go/telemetrytest"
	authv1 "github.com/amsokol/unisono/library/go/generated/unisono/auth/v1"
	"github.com/amsokol/unisono/library/go/unisono"
)

const listDecisions = "library.books.v1.OrdersService/ListOrderDecisions"

// decides has always one thing more to tell.
type decides struct {
	booksv1.UnimplementedOrdersServiceHandler
}

func (decides) ListOrderDecisions(_ context.Context, asked *booksv1.ListOrderDecisionsRequest) (*booksv1.ListOrderDecisionsResponse, error) {
	return booksv1.ListOrderDecisionsResponse_builder{Mark: new(asked.GetAfter() + "+")}.Build(), nil
}

// Nobody has called, so each round begins a chain, also when the listener was begun in the step of something else.
func TestEachRoundOfAListenerIsAChainOfItsOwn(t *testing.T) { //nolint:paralleltest // See watch.
	seen := watch(t)
	program := ofTheBooks(t, seen.sends.Calls(), unisono.LogCalls(), anything{of: []protoreflect.ExtensionType{journalv1.E_Journaled, authv1.E_Callers}})
	orders := component(t, program, func(server *connect.Server) { booksv1.RegisterOrdersServiceHandler(server, decides{}) })
	ctx, begins := seen.sends.TracerProvider().Tracer("library").Start(t.Context(), "begin")
	begins.End()
	ctx, stop := context.WithCancel(ctx)
	mark := "0"
	listener := unisono.Listener[*booksv1.ListOrderDecisionsRequest, *booksv1.ListOrderDecisionsResponse]{
		Every: time.Millisecond,
		Mark:  func(context.Context) (string, error) { return mark, nil },
		Heard: func(ctx context.Context, _ string, news *booksv1.ListOrderDecisionsResponse) (bool, error) {
			switch mark = news.GetMark(); mark {
			case "0+":
				slog.WarnContext(ctx, "at work")
			case "0++":
				return false, errors.New("a listener that broke")
			default:
				stop()
				<-unisono.HungUp(ctx)
				return false, ctx.Err()
			}
			return true, nil
		},
		Begin: func(context.Context, string, string) (bool, error) { return false, nil },
	}
	client := booksv1.NewOrdersServiceClient(program.Nearby(orders))
	if err := program.ListenUntil(ctx, unisono.Nobody, client.ListOrderDecisions, listener); err != nil {
		t.Fatal(err)
	}
	line := func(text string) telemetrytest.Line {
		var found telemetrytest.Line
		seen.Until(t, func() bool {
			for _, line := range seen.Lines() {
				if line.Text == text {
					found = line
				}
			}
			return found.Text != ""
		})
		return found
	}
	const round, asks = "test consumer hear order.decided", "  test client " + listDecisions
	works, failed := line("at work"), line("the listener did not do its work")
	for _, one := range []telemetrytest.Line{works, failed} {
		if one.Chain == begins.SpanContext().TraceID().String() || one.Fields["rpc.method"] != listDecisions || one.Fields["method"] != "" {
			t.Errorf("%+v", one)
		}
	}
	steps := seen.expect(t, works.Chain, round, asks, "    test server "+listDecisions)
	hears := named(t, steps, "hear order.decided")
	if hears.ID != works.Step || hears.Parent != "" || !maps.Equal(hears.Attributes, map[string]string{
		"rpc.method": listDecisions, "messaging.system.name": "unisono", "messaging.operation.name": "hear",
		"messaging.operation.type": "process", "messaging.destination.name": "order.decided",
	}) {
		t.Errorf("%+v", hears)
	}
	seen.expect(t, failed.Chain, round+" unknown!", asks, "    test server "+listDecisions)
	// To be told to stop is no failure.
	seen.Until(t, func() bool {
		rounds := 0
		for _, step := range seen.Steps() {
			if step.Kind != "consumer" {
				continue
			}
			rounds++
			if step.HasFailed != (step.Chain == failed.Chain) {
				t.Fatalf("%+v", step)
			}
		}
		return rounds == 3
	})
	if strings.Contains(seen.Raw(), "a listener that broke") {
		t.Error("the words of the error are there")
	}
}
