//! JavaScript the crate builds on, kept once per runtime.
//!
//! [`Function::from_constructor`](crate::Function::from_constructor) is
//! partly written in JavaScript: a host function cannot be a constructor, so
//! it is wrapped in an ordinary JavaScript function. The intrinsics that
//! wrapper uses (`Object.defineProperty`, `Reflect.apply`, `TypeError`) are
//! captured when the runtime is created, before any user code runs, together
//! with `HermesInternal.enablePromiseRejectionTracker` for
//! [`Runtime::set_promise_rejection_tracker`](crate::Runtime::set_promise_rejection_tracker).
//! Capturing them is a handful of property reads. The constructor script
//! itself is loaded on first use, once per runtime, and receives the
//! captured intrinsics as arguments. Code that later replaces those globals
//! does not affect either feature, and runtimes that never make a
//! constructor never pay for loading the script.
//!
//! The constructor script ships compiled, in `helpers.hbc`, so the lean
//! engine (without the `compiler` feature) runs it too. The
//! `bytecode_is_current` test checks that the file matches [`SOURCE`]; after
//! a change to the script or an engine update, rebuild it with
//! `RUSTY_HERMES_BLESS=1 cargo test --lib helpers`.

use std::cell::OnceCell;
use std::rc::Rc;

use crate::error::{Error, Result};
use crate::runtime_data::RuntimeDataKey;
use crate::{Function, Object, Persistent, Runtime, Value};

/// Runtime data slot holding the [`Helpers`].
// 5d1b8e4c-2f7a-4c39-9e06-b8a41c7d3f52
const HELPERS: RuntimeDataKey = RuntimeDataKey::from_u128(0x5d1b8e4c_2f7a_4c39_9e06_b8a41c7d3f52);

/// Evaluates to a function that takes the captured intrinsics
/// `(defineProperty, apply, TypeErrorCtor)` and returns
/// `constructorFactory(name, length, init)`. The script reads no globals.
///
/// `constructorFactory` turns a host function into a constructor: an
/// ordinary JavaScript function, so `new`, `instanceof`, `.prototype` and
/// `class ... extends` all work, whose body runs the host function with the
/// new object as `this`. Named through a computed key so `.name` is right.
/// The `length` descriptor has a null prototype, so properties added to
/// `Object.prototype` cannot leak into it.
#[cfg_attr(not(feature = "compiler"), allow(dead_code))]
const SOURCE: &str = r#"(function (defineProperty, apply, TypeErrorCtor) {
  "use strict";
  return function constructorFactory(name, length, init) {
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
})"#;

/// The intrinsics the crate's JavaScript relies on, captured before user code
/// runs.
struct Intrinsics {
    define_property: Persistent,
    apply: Persistent,
    type_error: Persistent,
    /// `HermesInternal` and its `enablePromiseRejectionTracker`; `None` when
    /// the runtime has no `HermesInternal` object or it has no such function.
    rejection_tracker: Option<(Persistent, Persistent)>,
}

impl Intrinsics {
    /// Read the intrinsics from `rt`'s globals.
    fn capture(rt: &Runtime) -> Result<Self> {
        let global = rt.global();
        let object = global.get("Object")?.into_object()?;
        let reflect = global.get("Reflect")?.into_object()?;
        let internal = global.get("HermesInternal")?;
        let rejection_tracker = match internal.into_object() {
            Ok(internal) => internal
                .get("enablePromiseRejectionTracker")?
                .into_function()
                .ok()
                .map(|enable| (Persistent::new(internal), Persistent::new(enable))),
            Err(_) => None,
        };
        Ok(Intrinsics {
            define_property: Persistent::new(object.get("defineProperty")?),
            apply: Persistent::new(reflect.get("apply")?),
            type_error: Persistent::new(global.get("TypeError")?),
            rejection_tracker,
        })
    }
}

/// [`SOURCE`] compiled with the default [`CompileOptions`](crate::CompileOptions)
/// under [`SOURCE_URL`].
const BYTECODE: &[u8] = include_bytes!("helpers.hbc");

pub(crate) struct Helpers {
    intrinsics: Intrinsics,
    /// `constructorFactory`, once compiled.
    constructor_factory: OnceCell<Persistent>,
}

impl Helpers {
    /// The constructor factory, compiling the script and running it with the
    /// captured intrinsics on first use.
    pub(crate) fn constructor_factory<'rt>(&self, rt: &'rt Runtime) -> Result<Function<'rt>> {
        if let Some(factory) = self.constructor_factory.get() {
            return factory.get(rt)?.into_function();
        }
        let make = rt.eval_bytes(BYTECODE, SOURCE_URL);
        // An engine of another bytecode version cannot run the shipped
        // bytecode; with a compiler, compile the script instead.
        #[cfg(feature = "compiler")]
        let make = make.or_else(|_| rt.eval_with_url(SOURCE, SOURCE_URL));
        let make = make?.into_function()?;
        let i = &self.intrinsics;
        let factory = make
            .call(&[
                i.define_property.get(rt)?,
                i.apply.get(rt)?,
                i.type_error.get(rt)?,
            ])?
            .into_function()?;
        // Compiling and running the script cannot reach the helpers again,
        // so the cell is still empty here.
        let _ = self
            .constructor_factory
            .set(Persistent::new(factory.duplicate()?));
        Ok(factory)
    }

    /// Hand `on_unhandled` and `on_handled` to the engine's promise rejection
    /// tracker, reporting every rejection reason.
    pub(crate) fn enable_rejection_tracker<'rt>(
        &self,
        rt: &'rt Runtime,
        on_unhandled: Function<'rt>,
        on_handled: Function<'rt>,
    ) -> Result<()> {
        let Some((internal, enable)) = &self.intrinsics.rejection_tracker else {
            return Err(Error::RuntimeError(
                "promise rejection tracking needs HermesInternal, which this runtime does not \
                 enable"
                    .into(),
            ));
        };
        // A null prototype, so properties added to `Object.prototype` cannot
        // leak into the options. `allRejections` reports every reason, not
        // only errors from the engine's whitelist.
        let options = Object::create_with_prototype(rt, &Value::null(rt))?;
        options.set("allRejections", true)?;
        options.set("onUnhandled", on_unhandled)?;
        options.set("onHandled", on_handled)?;
        enable
            .get(rt)?
            .into_function()?
            .call_with_this(&internal.get(rt)?, &[options.into()])?;
        Ok(())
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
            constructor_factory: OnceCell::new(),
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

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use super::*;

    /// `helpers.hbc` is [`SOURCE`] compiled by the linked engine. Set
    /// `RUSTY_HERMES_BLESS=1` to rewrite it.
    #[test]
    fn bytecode_is_current() {
        let compiled =
            crate::compile(SOURCE, SOURCE_URL, &crate::CompileOptions::default()).unwrap();
        if std::env::var_os("RUSTY_HERMES_BLESS").is_some() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/helpers.hbc");
            std::fs::write(path, &compiled).unwrap();
        } else {
            assert!(
                compiled == BYTECODE,
                "src/helpers.hbc is out of date: rebuild it with \
                 `RUSTY_HERMES_BLESS=1 cargo test --lib helpers`"
            );
        }
    }
}
