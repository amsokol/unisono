//! The wishes for books. What one person orders, another one approves.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use books_api::{
    DecideOrderRequest, DecideOrderResponse, GetOrderRequest, GetOrderResponse,
    ListOrderDecisionsRequest, ListOrderDecisionsResponse, Order, OrderBookRequest,
    OrderBookResponse, OrderDecision, OrderState, OrdersService, OrdersServiceExt,
    orders_service::{DecideOrder, GetOrder},
};
use buffa_types::google::protobuf;
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use jiff::Timestamp;
use unisono::problem::Problem;
use unisono_sign_in::Caller;

/// How many decisions are told at once when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 100;

/// The orders, and what has been decided about them.
pub struct Orders {
    book: Mutex<Book>,
    /// When the program has started. All stands in memory, so the numbers begin anew then, and this tells
    /// the marks and the decisions of now from those that an agent has from before.
    since: i64,
}

/// Each with the one who made the order.
#[derive(Default)]
struct Book {
    orders: Vec<(String, Order)>,
    /// In the order in which it was decided. The mark after one is its place here.
    decisions: Vec<(String, OrderDecision)>,
}

impl Orders {
    /// The service without any orders yet.
    #[must_use]
    pub fn service() -> Router {
        let orders = Self {
            book: Mutex::default(),
            since: Timestamp::now().as_millisecond(),
        };
        OrdersServiceExt::register(Arc::new(orders), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The place that a mark names, when it is one of now.
    fn place(&self, mark: &str) -> Option<usize> {
        let (since, place) = mark.split_once('-')?;
        let is_of_now = since.parse() == Ok(self.since);
        place.parse().ok().filter(|_| is_of_now)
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
        // That somebody else has one with this number is nobody's business.
        let own = |(by, order): &&(String, Order)| {
            *by == reader.id && order.order_id.as_deref() == request.order_id
        };
        let found = book.orders.iter().find(own);
        let (_, order) = found.ok_or_else(|| not_found(GetOrder::ORDER_NOT_FOUND))?;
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
        let decisions = &self.all().decisions;
        let mut mark = decisions.len();
        let mut events = Vec::new();
        if let Some(after) = request.after {
            let known = self.place(after).filter(|after| *after <= mark);
            let after = known.ok_or_else(|| {
                ConnectError::out_of_range("Nobody knows any more what came after this mark.")
            })?;
            let limit = usize::try_from(request.limit.unwrap_or(USUALLY)).unwrap_or_default();
            let mine = decisions
                .iter()
                .zip(1..)
                .skip(after)
                .filter(|((by, one), _)| {
                    let order = one.order.order_id.as_deref();
                    *by == reader.id && (request.order_id.is_none() || order == request.order_id)
                });
            for ((_, decision), place) in mine.take(limit) {
                events.push(decision.clone());
                if events.len() == limit {
                    mark = place;
                }
            }
        }
        Response::ok(ListOrderDecisionsResponse {
            events,
            mark: Some(format!("{}-{mark}", self.since)),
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
        let now = protobuf::Timestamp {
            seconds: Timestamp::now().as_second(),
            ..protobuf::Timestamp::default()
        };
        let decision = OrderDecision {
            event_id: Some(format!("decision-{}-{}", self.since, decisions.len() + 1)),
            happened_at: now.into(),
            order: order.clone().into(),
            ..OrderDecision::default()
        };
        decisions.push((by.clone(), decision));
        Response::ok(DecideOrderResponse {
            order: order.clone().into(),
            ..DecideOrderResponse::default()
        })
    }
}
