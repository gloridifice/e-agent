//! Immutable worker behavior. The binding supplies an owned context per invocation.
use std::{future::Future, pin::Pin};

use e_runtime::{OperationId, PromptInput, RuntimeError, RuntimeErrorKind};

pub enum Feature<H> {
    Supported(H),
    Unsupported,
}

pub type Preparation<T> = Pin<Box<dyn Future<Output = Result<T, RuntimeError>> + Send + 'static>>;
pub type Handler<C, R, T> = fn(C, OperationId, R) -> Preparation<T>;

pub trait SteeringContext: Send + 'static {
    type Steer: Send + 'static;
    type Withdrawal: Send + 'static;
}

pub struct SteeringSlots<C: SteeringContext> {
    pub steering: Feature<Handler<C, PromptInput, C::Steer>>,
    pub withdrawal: Feature<Handler<C, OperationId, C::Withdrawal>>,
}

pub struct SteeringFeatures<C: SteeringContext>(SteeringSlots<C>);

impl<C: SteeringContext> SteeringFeatures<C> {
    pub const fn new(slots: SteeringSlots<C>) -> Self {
        assert!(
            !matches!(
                (&slots.steering, &slots.withdrawal),
                (Feature::Unsupported, Feature::Supported(_))
            ),
            "withdrawal requires steering"
        );
        Self(slots)
    }

    pub fn steer(
        &self,
        ctx: C,
        operation: OperationId,
        input: PromptInput,
    ) -> Preparation<C::Steer> {
        start(&self.0.steering, ctx, operation, input)
    }

    pub fn withdraw(
        &self,
        ctx: C,
        attempt: OperationId,
        target: OperationId,
    ) -> Preparation<C::Withdrawal> {
        start(&self.0.withdrawal, ctx, attempt, target)
    }
}

fn start<C, R, T: 'static>(
    slot: &Feature<Handler<C, R, T>>,
    context: C,
    operation: OperationId,
    request: R,
) -> Preparation<T> {
    match slot {
        Feature::Supported(handler) => handler(context, operation, request),
        Feature::Unsupported => Box::pin(async {
            Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "Native operation unavailable on this adapter",
            ))
        }),
    }
}
