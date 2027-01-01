//! The contract of the loans, with a folder for each plugin and the messages in a module of another
//! name. An application may lay the code out like this, and a program takes the contract as well.

#[rustfmt::skip]
#[path = "../generated/buffa/mod.rs"]
#[allow(
    warnings,
    clippy::all,
    clippy::expect_used,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
pub mod messages;

#[rustfmt::skip]
#[path = "../generated/connect/mod.rs"]
#[allow(
    warnings,
    clippy::all,
    clippy::expect_used,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
pub mod services;

#[rustfmt::skip]
#[path = "../generated/validate/mod.rs"]
#[allow(
    warnings,
    clippy::all,
    clippy::expect_used,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
pub mod limits;

include!("../generated/library.loans.v1.contract.rs");

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use connectrpc::{
        ErrorCode, Interceptor, RequestContext, Response, Router, ServiceRequest, ServiceResult,
    };
    use unisono::{Extension, InputCheck, Program};

    use crate::{
        CONTRACT,
        messages::library::loans::v1::{
            LendBookRequest, LendBookResponse, ListLoansRequest, ListLoansResponse,
            ListNewLoansRequest, ListNewLoansResponse, ReturnBookRequest, ReturnBookResponse,
        },
        services::library::loans::v1::{LoansService, LoansServiceClient, LoansServiceExt},
    };

    /// Lends nothing.
    struct Closed;

    #[expect(
        refining_impl_trait,
        clippy::unused_async_trait_impl,
        reason = "the answers borrow nothing and wait for nothing"
    )]
    impl LoansService for Closed {
        async fn lend_book(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, LendBookRequest>,
        ) -> ServiceResult<LendBookResponse> {
            Response::ok(LendBookResponse::default())
        }

        async fn list_loans(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListLoansRequest>,
        ) -> ServiceResult<ListLoansResponse> {
            Response::ok(ListLoansResponse::default())
        }

        async fn return_book(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ReturnBookRequest>,
        ) -> ServiceResult<ReturnBookResponse> {
            Response::ok(ReturnBookResponse::default())
        }

        async fn list_new_loans(
            &self,
            _: RequestContext,
            _: ServiceRequest<'_, ListNewLoansRequest>,
        ) -> ServiceResult<ListNewLoansResponse> {
            Response::ok(ListNewLoansResponse::default())
        }
    }

    /// Lets everything pass.
    struct Anything;

    impl Interceptor for Anything {}

    impl Extension for Anything {
        fn options(&self) -> &'static [&'static str] {
            &[
                "library.journal.v1.journaled",
                "unisono.auth.v1.callers",
                "unisono.authz.v1.to_call",
                "unisono.authz.v1.to_see",
            ]
        }
    }

    #[tokio::test]
    async fn a_program_takes_the_contract_with_its_methods_and_limits() {
        let extensions: Vec<Arc<dyn Extension>> = vec![Arc::new(Anything), Arc::new(InputCheck)];
        let program = Program::new("test", "1.0.0", &[CONTRACT], extensions).unwrap();
        let services = LoansServiceExt::register(Arc::new(Closed), Router::new());
        let loans = program.component(services).unwrap();
        // It opens the tools too.
        let _ = program.open(std::slice::from_ref(&loans)).unwrap();
        let client = program.nearby(&loans).client(LoansServiceClient::new);
        client
            .list_loans(ListLoansRequest::default())
            .await
            .unwrap();
        let too_long = LendBookRequest::default().with_book_id("a").with_days(31);
        let refused = client.lend_book(too_long).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
    }
}
