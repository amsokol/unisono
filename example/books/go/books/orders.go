package books

import (
	"context"
	"fmt"
	"strconv"
	"strings"
	"sync"
	"time"

	"connectrpc.com/connect/v2"
	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/types/known/timestamppb"

	booksv1 "github.com/amsokol/unisono/example/books/api/generated/go/library/books/v1"
	"github.com/amsokol/unisono/extensions/sign-in/go/signin"
)

// usually is how many decisions are told at once when whoever calls does not say it. The contract tells of it.
const usually = 100

// Orders are the wishes for books. What one person orders, another one approves.
type Orders struct {
	// since is when the program has started. All stands in memory, so the numbers begin anew then, and this tells
	// the marks and the decisions of now from those that an agent has from before.
	since int64

	mu     sync.Mutex
	orders []ordered
	// In the order in which it was decided. The mark after one is its place here, and 0 stands before all.
	decisions []decided
}

// Each with the one who has made the order.
type (
	ordered struct {
		by    string
		order *booksv1.Order
	}
	decided struct {
		by       string
		decision *booksv1.OrderDecision
	}
)

// NewOrders gives none yet.
func NewOrders() *Orders { return &Orders{since: time.Now().UnixMilli()} }

// Orders is the service.
func (o *Orders) Orders(server *connect.Server) { booksv1.RegisterOrdersServiceHandler(server, o) }

// OrderBook takes a wish of whoever calls.
func (o *Orders) OrderBook(ctx context.Context, request *booksv1.OrderBookRequest) (*booksv1.OrderBookResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	order := booksv1.Order_builder{
		OrderId: proto.String(fmt.Sprintf("order-%d", len(o.orders)+1)),
		Title:   proto.String(request.GetTitle()),
		State:   booksv1.OrderState_ORDER_STATE_WAITING.Enum(),
	}.Build()
	o.orders = append(o.orders, ordered{reader.ID, order})
	return booksv1.OrderBookResponse_builder{Order: proto.CloneOf(order)}.Build(), nil
}

// GetOrder gives an order of whoever calls.
func (o *Orders) GetOrder(ctx context.Context, request *booksv1.GetOrderRequest) (*booksv1.GetOrderResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	order := o.of(reader, request.GetOrderId())
	if order == nil {
		return nil, booksv1.OrdersServiceGetOrderProblem_ORDER_NOT_FOUND.With(noOrder())
	}
	return booksv1.GetOrderResponse_builder{Order: proto.CloneOf(order)}.Build(), nil
}

// ListOrderDecisions gives what has been decided about the orders of whoever calls since the mark that they have.
func (o *Orders) ListOrderDecisions(ctx context.Context, request *booksv1.ListOrderDecisionsRequest) (*booksv1.ListOrderDecisionsResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	mark := len(o.decisions)
	after := mark
	if request.HasAfter() {
		place, is := o.place(request.GetAfter())
		if !is {
			return nil, connect.NewError(connect.CodeOutOfRange, "Nobody knows any more what came after this mark.")
		}
		after = place
	}
	// Whoever waits for an order that is not there would wait for ever.
	if request.HasOrderId() && o.of(reader, request.GetOrderId()) == nil {
		return nil, booksv1.OrdersServiceListOrderDecisionsProblem_ORDER_NOT_FOUND.With(noOrder())
	}
	limit := usually
	if request.HasLimit() {
		limit = int(request.GetLimit())
	}
	var events []*booksv1.OrderDecision
	for place, one := range o.decisions[after:] {
		order := one.decision.GetOrder()
		fits := one.by == reader.ID && (!request.HasOrderId() || order.GetOrderId() == request.GetOrderId()) &&
			(!request.HasState() || order.GetState() == request.GetState())
		if !fits {
			continue
		}
		// Nobody changes a decision, so it needs no copy.
		events = append(events, one.decision)
		if len(events) == limit {
			mark = after + place + 1
			break
		}
	}
	return booksv1.ListOrderDecisionsResponse_builder{
		Events: events, Mark: proto.String(fmt.Sprintf("%d-%d", o.since, mark)),
	}.Build(), nil
}

// DecideOrder decides about an order of somebody else.
func (o *Orders) DecideOrder(ctx context.Context, request *booksv1.DecideOrderRequest) (*booksv1.DecideOrderResponse, error) {
	reader, err := signin.CallerOf(ctx)
	if err != nil {
		return nil, err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	var found ordered
	for _, one := range o.orders {
		if one.order.GetOrderId() == request.GetOrderId() {
			found = one
		}
	}
	switch {
	case found.order == nil:
		return nil, booksv1.OrdersServiceDecideOrderProblem_ORDER_NOT_FOUND.With(noOrder())
	case found.by == reader.ID:
		return nil, booksv1.OrdersServiceDecideOrderProblem_OWN_ORDER.With(
			connect.NewError(connect.CodePermissionDenied, "Somebody else has to decide about an order of your own."))
	case found.order.GetState() != booksv1.OrderState_ORDER_STATE_WAITING:
		return nil, booksv1.OrdersServiceDecideOrderProblem_ALREADY_DECIDED.With(
			connect.NewError(connect.CodeFailedPrecondition, "Somebody has already decided about this order."))
	}
	state := booksv1.OrderState_ORDER_STATE_REFUSED
	if request.GetApproved() {
		state = booksv1.OrderState_ORDER_STATE_APPROVED
	}
	found.order.SetState(state)
	o.decisions = append(o.decisions, decided{found.by, booksv1.OrderDecision_builder{
		EventId:    proto.String(fmt.Sprintf("decision-%d-%d", o.since, len(o.decisions)+1)),
		HappenedAt: timestamppb.Now(),
		Order:      proto.CloneOf(found.order),
	}.Build()})
	return booksv1.DecideOrderResponse_builder{Order: proto.CloneOf(found.order)}.Build(), nil
}

// of gives the order with this number, when this reader has made it, or nil. That somebody else has one with this
// number is nobody's business.
func (o *Orders) of(reader *signin.Caller, number string) *booksv1.Order {
	for _, one := range o.orders {
		if one.by == reader.ID && one.order.GetOrderId() == number {
			return one.order
		}
	}
	return nil
}

// place is the one that a mark names, when it is one of now.
func (o *Orders) place(mark string) (int, bool) {
	since, place, _ := strings.Cut(mark, "-")
	number, err := strconv.Atoi(place)
	return number, err == nil && since == strconv.FormatInt(o.since, 10) && 0 <= number && number <= len(o.decisions)
}

func noOrder() error {
	return connect.NewError(connect.CodeNotFound, "There is no order with this number.")
}
