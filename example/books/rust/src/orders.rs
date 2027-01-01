//! The wishes for books. What one person orders, another one approves.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use books_api::{
    DecideOrderRequest, DecideOrderResponse, GetOrderRequest, GetOrderResponse,
    ListOrderDecisionsRequest, ListOrderDecisionsResponse, Order, OrderBookRequest,
    OrderBookResponse, OrderDecision, OrderState, OrdersService, OrdersServiceExt,
    orders_service::{DecideOrder, GetOrder, ListOrderDecisions},
};
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use unisono::problem::Problem;
use unisono_auth::Caller;

use crate::news::News;

/// The orders, and what has been decided about them.
pub struct Orders(Mutex<Book>);

/// Each with the one who made the order.
struct Book {
    orders: Vec<(String, Order)>,
    decisions: News<(String, OrderDecision)>,
}

impl Book {
    /// The order with this number, when this reader has made it. That somebody else has one with this
    /// number is nobody's business.
    fn order_of(&self, reader: &str, number: Option<&str>) -> Option<&Order> {
        let own =
            |(by, order): &&(String, Order)| by == reader && order.order_id.as_deref() == number;
        self.orders.iter().find(own).map(|(_, order)| order)
    }
}

impl Orders {
    /// The service without any orders yet.
    #[must_use]
    pub fn service() -> Router {
        let book = Book {
            orders: Vec::new(),
            decisions: News::new(),
        };
        OrdersServiceExt::register(Arc::new(Self(Mutex::new(book))), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Book> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn not_found(problem: impl Problem) -> ConnectError {
    problem.with(ConnectError::not_found(
        "There is no order with this number.",
    ))
}

impl OrdersService for Orders {
    async fn order_book(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, OrderBookRequest>,
    ) -> ServiceResult<OrderBookResponse> {
        let reader = Caller::of(&call)?;
        let orders = &mut self.all().orders;
        let order = Order::default()
            .with_order_id(format!("order-{}", orders.len() + 1))
            .with_title(request.title.unwrap_or_default())
            .with_state(OrderState::ORDER_STATE_WAITING);
        orders.push((reader.id.clone(), order.clone()));
        Response::ok(OrderBookResponse {
            order: order.into(),
            ..OrderBookResponse::default()
        })
    }

    async fn get_order(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, GetOrderRequest>,
    ) -> ServiceResult<GetOrderResponse> {
        let reader = Caller::of(&call)?;
        let book = self.all();
        let found = book.order_of(&reader.id, request.order_id);
        let order = found.ok_or_else(|| not_found(GetOrder::ORDER_NOT_FOUND))?;
        Response::ok(GetOrderResponse {
            order: order.clone().into(),
            ..GetOrderResponse::default()
        })
    }

    async fn list_order_decisions(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, ListOrderDecisionsRequest>,
    ) -> ServiceResult<ListOrderDecisionsResponse> {
        let reader = Caller::of(&call)?;
        let book = self.all();
        let fits = |(by, decision): &(String, OrderDecision)| {
            let order = &decision.order;
            *by == reader.id
                && (request.order_id.is_none() || order.order_id.as_deref() == request.order_id)
                && (request.state.is_none() || order.state == request.state)
        };
        let (events, mark) = book.decisions.since(request.after, request.limit, fits)?;
        // Whoever waits for an order that is not there would wait for ever.
        if request.order_id.is_some() {
            let found = book.order_of(&reader.id, request.order_id);
            found.ok_or_else(|| not_found(ListOrderDecisions::ORDER_NOT_FOUND))?;
        }
        let events = events.into_iter().map(|(_, decision)| decision.clone());
        Response::ok(ListOrderDecisionsResponse {
            events: events.collect(),
            mark: Some(mark),
            ..ListOrderDecisionsResponse::default()
        })
    }

    async fn decide_order(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, DecideOrderRequest>,
    ) -> ServiceResult<DecideOrderResponse> {
        let reader = Caller::of(&call)?;
        let mut book = self.all();
        let Book { orders, decisions } = &mut *book;
        let found = orders
            .iter_mut()
            .find(|(_, order)| order.order_id.as_deref() == request.order_id);
        let (by, order) = found.ok_or_else(|| not_found(DecideOrder::ORDER_NOT_FOUND))?;
        if *by == reader.id {
            let text = "Somebody else has to decide about an order of your own.";
            return Err(DecideOrder::OWN_ORDER.with(ConnectError::permission_denied(text)));
        }
        if order.state != Some(OrderState::ORDER_STATE_WAITING.into()) {
            let text = "Somebody has already decided about this order.";
            return Err(DecideOrder::ALREADY_DECIDED.with(ConnectError::failed_precondition(text)));
        }
        let state = if request.approved == Some(true) {
            OrderState::ORDER_STATE_APPROVED
        } else {
            OrderState::ORDER_STATE_REFUSED
        };
        order.state = Some(state.into());
        decisions.add(|number, now| {
            let decision = OrderDecision {
                event_id: Some(format!("decision-{number}")),
                happened_at: now.into(),
                order: order.clone().into(),
                ..OrderDecision::default()
            };
            (by.clone(), decision)
        });
        Response::ok(DecideOrderResponse {
            order: order.clone().into(),
            ..DecideOrderResponse::default()
        })
    }
}
