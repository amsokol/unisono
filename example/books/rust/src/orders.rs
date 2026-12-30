//! The wishes for books. What one person orders, another one approves.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use books_api::{
    DecideOrderRequest, DecideOrderResponse, GetOrderRequest, GetOrderResponse, Order,
    OrderBookRequest, OrderBookResponse, OrderState, OrdersService, OrdersServiceExt,
    orders_service::{DecideOrder, GetOrder},
};
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use unisono::problem::Problem;
use unisono_sign_in::Caller;

/// The orders, each with the one who made it.
#[derive(Default)]
pub struct Orders(Mutex<Vec<(String, Order)>>);

impl Orders {
    /// The service without any orders yet.
    #[must_use]
    pub fn service() -> Router {
        OrdersServiceExt::register(Arc::new(Self::default()), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Vec<(String, Order)>> {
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
        let mut orders = self.all();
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
        let orders = self.all();
        // That somebody else has one with this number is nobody's business.
        let own = |(by, order): &&(String, Order)| {
            *by == reader.id && order.order_id.as_deref() == request.order_id
        };
        let found = orders.iter().find(own);
        let (_, order) = found.ok_or_else(|| not_found(GetOrder::ORDER_NOT_FOUND))?;
        Response::ok(GetOrderResponse {
            order: order.clone().into(),
            ..GetOrderResponse::default()
        })
    }

    async fn decide_order(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, DecideOrderRequest>,
    ) -> ServiceResult<DecideOrderResponse> {
        let reader = Caller::of(&call)?;
        let mut orders = self.all();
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
        Response::ok(DecideOrderResponse {
            order: order.clone().into(),
            ..DecideOrderResponse::default()
        })
    }
}
