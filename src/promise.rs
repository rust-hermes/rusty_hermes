use std::rc::Rc;

use crate::error::{Error, Result};
use crate::{Function, Object, Runtime, Value};

/// Receives promise rejections that no handler caught.
///
/// Install one with [`Runtime::set_promise_rejection_tracker`].
pub trait PromiseRejectionTracker: 'static {
    /// A rejection went unhandled. `id` numbers the reports, and the same
    /// `id` comes back through [`handled`](Self::handled) if a handler is
    /// attached later.
    fn unhandled<'a>(&self, rt: &'a Runtime, id: u64, reason: &Value<'a>, promise: &Object<'a>);

    /// A rejection already reported as unhandled has since been handled.
    fn handled<'a>(&self, _rt: &'a Runtime, _id: u64, _reason: &Value<'a>, _promise: &Object<'a>) {}
}

/// Hands the host callbacks to the engine's tracker. `allRejections` reports
/// every reason, not only errors from the engine's whitelist.
const ENABLE: &str = r#"(function (onUnhandled, onHandled) {
  HermesInternal.enablePromiseRejectionTracker({
    allRejections: true,
    onUnhandled: onUnhandled,
    onHandled: onHandled,
  });
})"#;

impl Runtime {
    /// Report promise rejections that no handler catches.
    ///
    /// This enables the engine's built-in tracker. It waits for a handler
    /// with the global `setTimeout` and `clearTimeout` (100 ms for
    /// `TypeError` and `ReferenceError` reasons, 2 s otherwise, as in the
    /// `promise` package that Hermes's `Promise` derives from), so those
    /// globals must exist before any promise rejects.
    ///
    /// Installing a tracker replaces the previous one.
    pub fn set_promise_rejection_tracker(
        &self,
        tracker: impl PromiseRejectionTracker,
    ) -> Result<()> {
        let tracker: Rc<dyn PromiseRejectionTracker> = Rc::new(tracker);
        let on_unhandled = {
            let tracker = Rc::clone(&tracker);
            Function::from_closure(self, "onUnhandled", 3, move |rt, _this, args| {
                let (id, promise) = report_args(rt, args)?;
                tracker.unhandled(rt, id, &args[1], &promise);
                Ok(Value::undefined(rt))
            })?
        };
        let on_handled = Function::from_closure(self, "onHandled", 3, move |rt, _this, args| {
            let (id, promise) = report_args(rt, args)?;
            tracker.handled(rt, id, &args[1], &promise);
            Ok(Value::undefined(rt))
        })?;
        let enable = self
            .eval_with_url(ENABLE, "<rusty_hermes promise tracker>")?
            .into_function()?;
        enable.call(&[on_unhandled.into(), on_handled.into()])?;
        Ok(())
    }
}

/// The engine calls both hooks as `(id, reason, promise)`.
fn report_args<'a>(_rt: &'a Runtime, args: &[Value<'a>]) -> Result<(u64, Object<'a>)> {
    if args.len() < 3 {
        return Err(Error::RuntimeError(
            "promise rejection tracker called with too few arguments".into(),
        ));
    }
    let id = args[0].as_number().unwrap_or(0.0) as u64;
    let promise = args[2].duplicate().into_object()?;
    Ok((id, promise))
}
