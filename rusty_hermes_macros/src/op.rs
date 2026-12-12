use proc_macro2::{Ident, Span, TokenStream};
use quote::quote;
use syn::{
    Attribute, FnArg, ItemFn, LitStr, Pat, Signature, Token, parse::Parse, parse::ParseStream,
};

pub struct OpArgs {
    pub name: Option<String>,
}

impl Parse for OpArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(OpArgs { name: None });
        }
        let ident: syn::Ident = input.parse()?;
        if ident != "name" {
            return Err(syn::Error::new_spanned(ident, "expected `name`"));
        }
        input.parse::<Token![=]>()?;
        let lit: LitStr = input.parse()?;
        Ok(OpArgs {
            name: Some(lit.value()),
        })
    }
}

/// Where an attribute of the annotated function ends up in the expansion.
enum AttrKind {
    /// `doc`: on the generated type, so the op shows up in rustdoc.
    Doc,
    /// `deprecated`: on every public item of the `impl` block (not on the
    /// type itself: the `impl` header would then use a deprecated type).
    Deprecated,
    /// `cfg`: on the type and its `impl` block, so they come and go together.
    Cfg,
    /// `allow`/`warn`/`deny`/`forbid`: on the type and on the user's body.
    Lint,
    /// `expect`: on the user's body only, where the expectation can be met;
    /// anywhere else it would warn as unfulfilled.
    Expect,
    /// Anything else (`inline`, `must_use`, ...): on `call`, as before.
    Other,
}

fn attr_kind(attr: &Attribute) -> AttrKind {
    let path = attr.path();
    if path.is_ident("doc") {
        AttrKind::Doc
    } else if path.is_ident("deprecated") {
        AttrKind::Deprecated
    } else if path.is_ident("cfg") {
        AttrKind::Cfg
    } else if path.is_ident("allow")
        || path.is_ident("warn")
        || path.is_ident("deny")
        || path.is_ident("forbid")
    {
        AttrKind::Lint
    } else if path.is_ident("expect") {
        AttrKind::Expect
    } else {
        AttrKind::Other
    }
}

/// Reject signature parts that the expansion cannot faithfully reproduce.
fn check_signature(sig: &Signature) -> syn::Result<()> {
    if let Some(t) = &sig.constness {
        return Err(syn::Error::new_spanned(
            t,
            "#[hermes_op] functions cannot be const",
        ));
    }
    if let Some(t) = &sig.asyncness {
        return Err(syn::Error::new_spanned(
            t,
            "#[hermes_op] functions cannot be async",
        ));
    }
    if let Some(t) = &sig.unsafety {
        return Err(syn::Error::new_spanned(
            t,
            "#[hermes_op] functions cannot be unsafe: JavaScript can call an op \
             with any arguments, so nothing can uphold its safety contract",
        ));
    }
    if let Some(abi) = &sig.abi {
        return Err(syn::Error::new_spanned(
            abi,
            "#[hermes_op] functions cannot have an explicit ABI",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "#[hermes_op] functions cannot be generic",
        ));
    }
    if let Some(wc) = &sig.generics.where_clause {
        return Err(syn::Error::new_spanned(
            wc,
            "#[hermes_op] functions cannot have a `where` clause",
        ));
    }
    if let Some(v) = &sig.variadic {
        return Err(syn::Error::new_spanned(
            v,
            "#[hermes_op] functions cannot be variadic",
        ));
    }
    Ok(())
}

pub fn expand(args: &OpArgs, func: &ItemFn) -> syn::Result<TokenStream> {
    let sig = &func.sig;
    let fn_name = &sig.ident;

    check_signature(sig)?;

    let js_name = args.name.clone().unwrap_or_else(|| crate::js_name(fn_name));
    let vis = &func.vis;
    let block = &func.block;
    let output = &sig.output;
    let inputs = &sig.inputs;

    let mut type_attrs = Vec::new();
    let mut impl_attrs = Vec::new();
    let mut call_attrs = Vec::new();
    let mut body_attrs = Vec::new();
    let mut deprecated_attrs = Vec::new();
    for attr in &func.attrs {
        match attr_kind(attr) {
            AttrKind::Doc => type_attrs.push(attr),
            AttrKind::Deprecated => deprecated_attrs.push(attr),
            AttrKind::Cfg => {
                type_attrs.push(attr);
                impl_attrs.push(attr);
            }
            AttrKind::Lint => {
                type_attrs.push(attr);
                body_attrs.push(attr);
            }
            AttrKind::Expect => body_attrs.push(attr),
            AttrKind::Other => call_attrs.push(attr),
        }
    }

    // Extract parameter names and types from the function signature.
    let mut param_names = Vec::new();
    let mut param_types = Vec::new();
    for input in inputs {
        match input {
            FnArg::Receiver(r) => {
                return Err(syn::Error::new_spanned(
                    r,
                    "#[hermes_op] functions cannot take `self`",
                ));
            }
            FnArg::Typed(pat_type) => match &*pat_type.pat {
                Pat::Ident(pat_ident) if pat_ident.subpat.is_none() => {
                    param_names.push(pat_ident.ident.clone());
                    param_types.push((*pat_type.ty).clone());
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "#[hermes_op] parameters must be plain identifiers",
                    ));
                }
            },
        }
    }

    let param_count = param_names.len() as u32;

    // Every local the expansion introduces uses a mixed-site span, so it can
    // neither shadow nor be shadowed by the user's parameters. Internal names
    // also get a `__` prefix, since a mixed-site span does not stop an
    // identifier pattern from resolving to a const or unit struct in scope.
    let ms = Span::mixed_site();
    let local = |name: &str| Ident::new(&format!("__{name}"), ms);
    let raw_rt = local("rt");
    let rt = Ident::new("rt", ms);
    let obj = Ident::new("obj", ms);
    let this = local("this");
    let args_ptr = local("args");
    let argc = local("argc");
    let user_data = local("user_data");
    let args_slice = local("args_slice");
    let undef = local("undef");
    let result = local("result");
    let f = local("f");
    let v = local("v");
    let e = local("e");
    let payload = local("payload");
    let body = local("body");

    // `call` keeps the user's parameter names, for rustdoc.
    let call_params = &param_names;
    let arg_locals: Vec<Ident> = (0..param_names.len())
        .map(|i| Ident::new(&format!("arg{i}"), ms))
        .collect();

    // Generate per-arg extraction code.
    let arg_extractions: Vec<TokenStream> = arg_locals
        .iter()
        .zip(param_types.iter())
        .enumerate()
        .map(|(i, (name, ty))| {
            quote! {
                let #name = match <#ty as ::rusty_hermes::__private::FromJsArg>::from_arg(
                    #raw_rt,
                    #args_slice.get(#i).unwrap_or(&#undef),
                ) {
                    ::std::result::Result::Ok(#v) => #v,
                    ::std::result::Result::Err(#e) => {
                        return ::rusty_hermes::__private::throw_error(#raw_rt, &#e);
                    }
                };
            }
        })
        .collect();

    Ok(quote! {
        #(#type_attrs)*
        #[allow(non_camel_case_types)]
        #vis enum #fn_name {}

        #(#impl_attrs)*
        impl #fn_name {
            /// The name of this op in JavaScript.
            #(#deprecated_attrs)*
            pub const NAME: &'static str = #js_name;

            /// The Rust implementation of this op.
            #(#deprecated_attrs)*
            #(#call_attrs)*
            #[allow(clippy::too_many_arguments)]
            pub fn call(#(#call_params: #param_types),*) #output {
                // The body lives in a nested function named like the op, so a
                // recursive op can call itself by name. It is declared in an
                // inner block so that it does not shadow a parameter that has
                // the op's name.
                let #body = {
                    #(#body_attrs)*
                    #[allow(clippy::too_many_arguments)]
                    fn #fn_name(#inputs) #output #block
                    #fn_name
                };
                #body(#(#call_params),*)
            }

            #[allow(deprecated)]
            unsafe extern "C" fn __trampoline(
                #raw_rt: *mut ::rusty_hermes::__private::HermesRt,
                #this: *const ::rusty_hermes::__private::HermesValue,
                #args_ptr: *const ::rusty_hermes::__private::HermesValue,
                #argc: usize,
                #user_data: *mut ::std::ffi::c_void,
            ) -> ::rusty_hermes::__private::HermesValue {
                let #args_slice = unsafe {
                    ::rusty_hermes::__private::borrow_args(#args_ptr, #argc)
                };
                let #undef = ::rusty_hermes::__private::undefined_value();
                let #result = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {
                    #(#arg_extractions)*
                    match unsafe { ::rusty_hermes::__private::IntoJsRet::into_ret(
                        Self::call(#(#arg_locals),*),
                        #raw_rt,
                    ) } {
                        ::std::result::Result::Ok(#v) => #v,
                        ::std::result::Result::Err(#e) => unsafe {
                            ::rusty_hermes::__private::throw_error(#raw_rt, &#e)
                        },
                    }
                }));
                match #result {
                    ::std::result::Result::Ok(#v) => #v,
                    ::std::result::Result::Err(#payload) => unsafe {
                        ::rusty_hermes::__private::throw_panic(#raw_rt, #payload)
                    },
                }
            }

            /// Create this op as a JS [`Function`](::rusty_hermes::Function).
            #(#deprecated_attrs)*
            #[allow(deprecated)]
            pub fn create(#rt: &::rusty_hermes::Runtime) -> ::rusty_hermes::Result<::rusty_hermes::Function<'_>> {
                ::rusty_hermes::__private::create_op(#rt, Self::NAME, #param_count, Self::__trampoline)
            }

            /// Register this op on the global object.
            #(#deprecated_attrs)*
            #[allow(deprecated)]
            pub fn register(#rt: &::rusty_hermes::Runtime) -> ::rusty_hermes::Result<()> {
                let #f = Self::create(#rt)?;
                #rt.global().set(Self::NAME, #f)
            }

            /// Register this op as a property of `obj`.
            #(#deprecated_attrs)*
            #[allow(deprecated)]
            pub fn register_on(#obj: &::rusty_hermes::Object<'_>) -> ::rusty_hermes::Result<()> {
                let #f = Self::create(#obj.runtime())?;
                #obj.set(Self::NAME, #f)
            }
        }
    })
}
