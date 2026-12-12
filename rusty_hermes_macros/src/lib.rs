mod attr;
mod from_js;
mod into_js;
mod op;

use proc_macro::TokenStream;
use syn::{DeriveInput, ItemFn, ext::IdentExt, parse_macro_input};

/// The JavaScript name for a Rust identifier: raw identifiers lose their
/// `r#` prefix, so `r#type` maps to the JS key `"type"`.
pub(crate) fn js_name(ident: &syn::Ident) -> String {
    ident.unraw().to_string()
}

/// Derive `IntoJs` for a struct or enum.
///
/// Raw identifiers lose their `r#` prefix: a field `r#type` is the JS key
/// `"type"`.
///
/// - Named structs become JS objects with field names as keys.
/// - Newtype structs are transparent (inner value is used directly).
/// - Tuple structs become JS arrays.
/// - Unit structs become `null`.
/// - Enum unit variants become JS strings (`"VariantName"`).
/// - Enum struct/tuple/newtype variants become `{"VariantName": payload}`.
///
/// The JS names can be changed with `#[hermes(...)]` attributes, shared with
/// `#[derive(FromJs)]`; see [`FromJs`](derive@FromJs#attributes). A field
/// marked `#[hermes(skip)]` is not written.
///
/// Types that implement `IntoJs` can also be returned from `#[hermes_op]`
/// functions.
#[proc_macro_derive(IntoJs, attributes(hermes))]
pub fn derive_into_js(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    into_js::expand(&input).into()
}

/// Derive `FromJs` for a struct or enum.
///
/// Raw identifiers lose their `r#` prefix: a field `r#type` is read from the
/// JS key `"type"`.
///
/// - Named structs are read from JS objects by field name.
/// - Newtype structs transparently convert the inner value.
/// - Tuple structs are read from JS arrays.
/// - Enum unit variants are read from JS strings.
/// - Enum struct/tuple/newtype variants are read from `{"VariantName": payload}`
///   (an object with exactly one own enumerable key).
///
/// Types that implement `FromJs` can also be used as `#[hermes_op]` function
/// arguments.
///
/// # Attributes
///
/// Both derives read the same `#[hermes(...)]` attributes:
///
/// | Attribute | On | Effect |
/// |---|---|---|
/// | `rename_all = "rule"` | struct | Renames every field. |
/// | `rename_all = "rule"` | enum | Renames every variant (not their fields). |
/// | `rename = "name"` | variant | The variant's JS name. |
/// | `rename_all = "rule"` | struct variant | Renames the variant's fields. |
/// | `rename = "name"` | named field | The field's JS key. |
/// | `default` | named field | `FromJs`: a missing (`undefined`) property becomes `Default::default()`. |
/// | `default = "path"` | named field | Same, calling the function `path()` instead. |
/// | `skip` | named field | Never converted: `IntoJs` leaves it out and `FromJs` fills it with `Default::default()` (or the `default = "path"` function), so the field's type must implement `Default` for `FromJs`. |
///
/// The rules are those of serde: `lowercase`, `UPPERCASE`, `PascalCase`,
/// `camelCase`, `snake_case`, `SCREAMING_SNAKE_CASE`, `kebab-case` and
/// `SCREAMING-KEBAB-CASE`. Fields are taken to be `snake_case` and variants
/// `PascalCase`. An explicit `rename` wins over `rename_all`. Two fields (or
/// variants) with the same JS name, `skip` together with `rename`, and field
/// attributes on tuple fields are compile errors.
///
/// ```ignore
/// #[derive(IntoJs, FromJs)]
/// #[hermes(rename_all = "camelCase")]
/// struct Settings {
///     user_name: String,              // "userName"
///     #[hermes(rename = "max-retries")]
///     max_retries: u32,               // "max-retries"
///     #[hermes(default)]
///     verbose: bool,                  // false when missing
///     #[hermes(default = "default_port")]
///     port: u16,                      // default_port() when missing
///     #[hermes(skip)]
///     cache: Vec<u8>,                 // never converted
/// }
/// ```
#[proc_macro_derive(FromJs, attributes(hermes))]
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
/// The attribute replaces the function with an uninhabited type (an empty
/// enum) of the same name that exposes `NAME`, `register`, `register_on`,
/// `create` and `call`. The type does not occupy the value namespace, so the
/// op's name stays usable for local variables and parameters; from Rust, call
/// the op with `name::call(..)`. Inside its own body a recursive op can call
/// itself by name.
///
/// Argument types must implement `FromJs` and the return type must implement
/// `IntoJs`; a `Result<T, E>` return (with `E: Into<rusty_hermes::Error>`) is
/// thrown into JavaScript as an exception. The JS name is the function name
/// (without any `r#` prefix); use `#[hermes_op(name = "customName")]` to
/// override it. `async`, `const`, `unsafe`, `extern`, type- or const-generic
/// functions and `where` clauses are rejected.
///
/// # Handles, the runtime and `this`
///
/// An op may declare one lifetime parameter (without bounds), the lifetime
/// of the runtime it is called on, and use it in handle arguments and return
/// values (`Value<'rt>`, `Object<'rt>`, `Function<'rt>`, ...). Elided
/// lifetimes (`Value<'_>`) work wherever Rust's elision rules allow them.
/// Two kinds of parameters take no JavaScript argument and may appear
/// anywhere in the list:
///
/// - `&Runtime` (or `&'rt Runtime`): the runtime the op is called on.
/// - `rusty_hermes::This<T>`: the call's `this`, converted with `FromJs`.
///
/// ```ignore
/// #[hermes_op]
/// fn set_on_this<'rt>(rt: &'rt Runtime, this: This<Object<'rt>>, key: String, v: Value<'rt>)
///     -> Result<Object<'rt>>
/// {
///     this.set(key.as_str(), v)?;
///     Ok(this.into_inner())
/// }
/// ```
///
/// The created function's `length` counts only the JavaScript
/// arguments (2 above). As for closures, returning a handle of another
/// runtime throws an error into JavaScript.
///
/// Doc comments and `#[cfg]` apply to the generated type, `#[deprecated]` to
/// its associated items;
/// lint attributes (`allow`, `deny`, ...) apply to the type and to the body,
/// and `#[expect]` to the body only. Other attributes go on `call`.
#[proc_macro_attribute]
pub fn hermes_op(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(attr as op::OpArgs);
    let func = parse_macro_input!(item as ItemFn);
    match op::expand(&args, &func) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}
