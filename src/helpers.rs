//! JavaScript helpers the crate builds on, kept once per runtime.
//!
//! [`Function::from_constructor`](crate::Function::from_constructor) and
//! [`Runtime::set_promise_rejection_tracker`](crate::Runtime::set_promise_rejection_tracker)
//! are partly written in JavaScript. The intrinsics those helpers use
//! (`Object.defineProperty`, `Reflect.apply`, `TypeError`, `HermesInternal`
//! and its `enablePromiseRejectionTracker`) are captured when the runtime is
//! created, before any user code runs: a handful of property reads. The
//! helper script itself is compiled on first use, once per runtime, and
//! receives the captured intrinsics as arguments. Code that later replaces
//! those globals does not affect the helpers, and runtimes that never use
//! them never pay for compiling the script.

use std::cell::OnceCell;
use std::rc::Rc;

use crate::error::{Error, Result};
use crate::runtime_data::RuntimeDataKey;
use crate::{Function, Persistent, Runtime, Value};

/// Runtime data slot holding the [`Helpers`].
// 5d1b8e4c-2f7a-4c39-9e06-b8a41c7d3f52
const HELPERS: RuntimeDataKey = RuntimeDataKey::from_u128(0x5d1b8e4c_2f7a_4c39_9e06_b8a41c7d3f52);

/// Evaluates to a function that takes the captured intrinsics
/// `(defineProperty, apply, TypeErrorCtor, internal, enableTracker)` and
/// returns an object holding `constructorFactory` and
/// `enableRejectionTracker`. The script reads no globals.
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
const SOURCE: &str = r#"(function (defineProperty, apply, TypeErrorCtor, internal, enableTracker) {
  "use strict";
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
})"#;

/// The intrinsics the helper script uses, captured before user code runs.
struct Intrinsics {
    define_property: Persistent,
    apply: Persistent,
    type_error: Persistent,
    /// `undefined` when the runtime has no `HermesInternal` object.
    internal: Persistent,
    /// `undefined` when `internal` is, or has no such property.
    enable_tracker: Persistent,
}

impl Intrinsics {
    /// Read the intrinsics from `rt`'s globals.
    fn capture(rt: &Runtime) -> Result<Self> {
        let global = rt.global();
        let object = global.get("Object")?.into_object()?;
        let reflect = global.get("Reflect")?.into_object()?;
        let internal = global.get("HermesInternal")?;
        let enable_tracker = if internal.is_object() {
            internal
                .duplicate()?
                .into_object()?
                .get("enablePromiseRejectionTracker")?
        } else {
            Value::undefined(rt)
        };
        let internal = if internal.is_object() {
            internal
        } else {
            Value::undefined(rt)
        };
        Ok(Intrinsics {
            define_property: Persistent::new(object.get("defineProperty")?),
            apply: Persistent::new(reflect.get("apply")?),
            type_error: Persistent::new(global.get("TypeError")?),
            internal: Persistent::new(internal),
            enable_tracker: Persistent::new(enable_tracker),
        })
    }
}

/// The compiled helper functions.
struct Built {
    constructor_factory: Persistent,
    /// `None` when the runtime has no `HermesInternal`.
    enable_rejection_tracker: Option<Persistent>,
}

pub(crate) struct Helpers {
    intrinsics: Intrinsics,
    built: OnceCell<Built>,
}

impl Helpers {
    /// Compile the helper script and run it with the captured intrinsics,
    /// unless that was done already.
    fn built(&self, rt: &Runtime) -> Result<&Built> {
        if let Some(built) = self.built.get() {
            return Ok(built);
        }
        let make = rt.eval_with_url(SOURCE, SOURCE_URL)?.into_function()?;
        let i = &self.intrinsics;
        let helpers = make
            .call(&[
                i.define_property.get(rt)?,
                i.apply.get(rt)?,
                i.type_error.get(rt)?,
                i.internal.get(rt)?,
                i.enable_tracker.get(rt)?,
            ])?
            .into_object()?;
        let constructor_factory =
            Persistent::new(helpers.get("constructorFactory")?.into_function()?);
        let enable = helpers.get("enableRejectionTracker")?;
        let enable_rejection_tracker = if enable.is_undefined() {
            None
        } else {
            Some(Persistent::new(enable.into_function()?))
        };
        // Building runs no code that can reach the helpers again, so the
        // cell is still empty here.
        Ok(self.built.get_or_init(|| Built {
            constructor_factory,
            enable_rejection_tracker,
        }))
    }

    pub(crate) fn constructor_factory<'rt>(&self, rt: &'rt Runtime) -> Result<Function<'rt>> {
        self.built(rt)?.constructor_factory.get(rt)?.into_function()
    }

    pub(crate) fn enable_rejection_tracker<'rt>(&self, rt: &'rt Runtime) -> Result<Function<'rt>> {
        match &self.built(rt)?.enable_rejection_tracker {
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

/// Capture the intrinsics for `rt` and keep them in its runtime data. Called
/// when the runtime is created; [`get`] retries if this failed.
pub(crate) fn install(rt: &Runtime) -> Result<Rc<Helpers>> {
    rt.set_data(
        HELPERS,
        Helpers {
            intrinsics: Intrinsics::capture(rt)?,
            built: OnceCell::new(),
        },
    );
    rt.data::<Helpers>(HELPERS)
        .ok_or_else(|| Error::RuntimeError("failed to store the runtime helpers".into()))
}

/// The helpers of `rt`, capturing the intrinsics first if needed.
pub(crate) fn get(rt: &Runtime) -> Result<Rc<Helpers>> {
    match rt.data::<Helpers>(HELPERS) {
        Some(h) => Ok(h),
        None => install(rt),
    }
}
