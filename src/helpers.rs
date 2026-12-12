//! JavaScript helpers the crate builds on, kept once per runtime.
//!
//! [`Function::from_constructor`](crate::Function::from_constructor) and
//! [`Runtime::set_promise_rejection_tracker`](crate::Runtime::set_promise_rejection_tracker)
//! are partly written in JavaScript. The helper functions are compiled once,
//! when the runtime is created and before any user code runs, and they keep
//! the intrinsics they use (`Object.defineProperty`, `Reflect.apply`,
//! `HermesInternal.enablePromiseRejectionTracker`) in their closure. Code
//! that later replaces those globals does not affect them, and no new module
//! is compiled per call.

use std::rc::Rc;

use crate::error::{Error, Result};
use crate::runtime_data::RuntimeDataKey;
use crate::{Function, Persistent, Runtime};

/// Runtime data slot holding the [`Helpers`].
// 5d1b8e4c-2f7a-4c39-9e06-b8a41c7d3f52
const HELPERS: RuntimeDataKey = RuntimeDataKey::from_u128(0x5d1b8e4c_2f7a_4c39_9e06_b8a41c7d3f52);

/// Evaluates to an object holding `constructorFactory` and
/// `enableRejectionTracker`.
///
/// `constructorFactory(name, length, init)` turns a host function into a
/// constructor: an ordinary JavaScript function, so `new`, `instanceof`,
/// `.prototype` and `class ... extends` all work, whose body runs the host
/// function with the new object as `this`. Named through a computed key so
/// `.name` is right.
///
/// `enableRejectionTracker(onUnhandled, onHandled)` hands the host callbacks
/// to the engine's tracker. `allRejections` reports every reason, not only
/// errors from the engine's whitelist. It is `undefined` when the runtime has
/// no `HermesInternal`.
///
/// Descriptor and option objects have a null prototype, so properties added
/// to `Object.prototype` cannot leak into them.
const SOURCE: &str = r#"(function () {
  const defineProperty = Object.defineProperty;
  const apply = Reflect.apply;
  const TypeErrorCtor = TypeError;
  const internal = typeof HermesInternal === "object" && HermesInternal !== null
    ? HermesInternal
    : undefined;
  const enableTracker = internal === undefined
    ? undefined
    : internal.enablePromiseRejectionTracker;

  const constructorFactory = function (name, length, init) {
    const C = { [name]: function () {
      if (new.target === undefined) {
        throw new TypeErrorCtor("Constructor " + name + " requires 'new'");
      }
      const result = apply(init, this, arguments);
      return (typeof result === "object" && result !== null) || typeof result === "function"
        ? result
        : this;
    } }[name];
    defineProperty(C, "length", { __proto__: null, value: length, configurable: true });
    return C;
  };

  const enableRejectionTracker = typeof enableTracker !== "function"
    ? undefined
    : function (onUnhandled, onHandled) {
        apply(enableTracker, internal, [{
          __proto__: null,
          allRejections: true,
          onUnhandled: onUnhandled,
          onHandled: onHandled,
        }]);
      };

  return {
    __proto__: null,
    constructorFactory: constructorFactory,
    enableRejectionTracker: enableRejectionTracker,
  };
})()"#;

pub(crate) struct Helpers {
    constructor_factory: Persistent,
    /// `None` when the runtime has no `HermesInternal`.
    enable_rejection_tracker: Option<Persistent>,
}

impl Helpers {
    pub(crate) fn constructor_factory<'rt>(&self, rt: &'rt Runtime) -> Result<Function<'rt>> {
        self.constructor_factory.get(rt)?.into_function()
    }

    pub(crate) fn enable_rejection_tracker<'rt>(&self, rt: &'rt Runtime) -> Result<Function<'rt>> {
        match &self.enable_rejection_tracker {
            Some(f) => f.get(rt)?.into_function(),
            None => Err(Error::RuntimeError(
                "promise rejection tracking needs HermesInternal, which this runtime does not \
                 enable"
                    .into(),
            )),
        }
    }
}

/// The URL the helper script is evaluated under. Code coverage results leave
/// it out.
pub(crate) const SOURCE_URL: &str = "<rusty_hermes helpers>";

/// Build the helpers for `rt` and keep them in its runtime data. Called when
/// the runtime is created; [`get`] retries if this failed.
pub(crate) fn install(rt: &Runtime) -> Result<Rc<Helpers>> {
    let helpers = rt.eval_with_url(SOURCE, SOURCE_URL)?.into_object()?;
    let constructor_factory = Persistent::new(helpers.get("constructorFactory")?.into_function()?);
    let enable = helpers.get("enableRejectionTracker")?;
    let enable_rejection_tracker = if enable.is_undefined() {
        None
    } else {
        Some(Persistent::new(enable.into_function()?))
    };
    rt.set_data(
        HELPERS,
        Helpers {
            constructor_factory,
            enable_rejection_tracker,
        },
    );
    rt.data::<Helpers>(HELPERS)
        .ok_or_else(|| Error::RuntimeError("failed to store the runtime helpers".into()))
}

/// The helpers of `rt`, building them first if needed.
pub(crate) fn get(rt: &Runtime) -> Result<Rc<Helpers>> {
    match rt.data::<Helpers>(HELPERS) {
        Some(h) => Ok(h),
        None => install(rt),
    }
}
