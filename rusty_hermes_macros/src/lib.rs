mod from_js;
mod into_js;
mod op;

use proc_macro::TokenStream;
use syn::{DeriveInput, ItemFn, parse_macro_input};

/// Derive `IntoJs` for a struct or enum.
///
/// - Named structs become JS objects with field names as keys.
/// - Newtype structs are transparent (inner value is used directly).
/// - Tuple structs become JS arrays.
/// - Unit structs become `null`.
/// - Enum unit variants become JS strings (`"VariantName"`).
/// - Enum struct/tuple/newtype variants become `{"VariantName": payload}`.
///
/// Types that implement `IntoJs` can also be returned from `#[hermes_op]`
/// functions.
#[proc_macro_derive(IntoJs)]
pub fn derive_into_js(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    into_js::expand(&input).into()
}

/// Derive `FromJs` for a struct or enum.
///
/// - Named structs are read from JS objects by field name.
/// - Newtype structs transparently convert the inner value.
/// - Tuple structs are read from JS arrays.
/// - Enum unit variants are read from JS strings.
/// - Enum struct/tuple/newtype variants are read from `{"VariantName": payload}`.
///
/// Types that implement `FromJs` can also be used as `#[hermes_op]` function
/// arguments.
#[proc_macro_derive(FromJs)]
pub fn derive_from_js(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    from_js::expand(&input).into()
}

/// Mark a function as a Hermes op: a host function with automatic argument
/// and return-value conversion.
///
/// ```ignore
/// #[hermes_op]
/// fn add(a: f64, b: f64) -> f64 {
///     a + b
/// }
///
/// add::register(&rt)?;          // as a global
/// add::register_on(&some_obj)?; // as a property of any object
/// let f = add::create(&rt)?;    // as a Function value
/// add::call(1.0, 2.0);          // the Rust implementation
/// ```
///
/// The attribute replaces the function with a struct of the same name that
/// exposes `NAME`, `register`, `register_on`, `create` and `call`. Argument
/// types must implement `FromJs` and the return type must implement `IntoJs`;
/// a `Result<T, E>` return (with `E: Into<rusty_hermes::Error>`) is thrown
/// into JavaScript as an exception. Use `#[hermes_op(name = "customName")]`
/// to override the JS function name.
#[proc_macro_attribute]
pub fn hermes_op(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as op::OpArgs);
    let func = parse_macro_input!(item as ItemFn);
    match op::expand(&args, &func) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}
