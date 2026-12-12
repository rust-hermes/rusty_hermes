use proc_macro2::{Ident, Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{
    Attribute, FnArg, GenericParam, ItemFn, Lifetime, LitStr, Pat, ReturnType, Signature, Token,
    parse::Parse, parse::ParseStream, spanned::Spanned,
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
    // One lifetime parameter is allowed: it names the runtime's lifetime, so
    // handle parameters and return values can be tied to it.
    let mut lifetimes = 0;
    for param in &sig.generics.params {
        match param {
            GenericParam::Lifetime(lt) => {
                lifetimes += 1;
                if lifetimes > 1 {
                    return Err(syn::Error::new_spanned(
                        lt,
                        "#[hermes_op] functions can have at most one lifetime \
                         parameter, the lifetime of the runtime",
                    ));
                }
                if lt.colon_token.is_some() {
                    return Err(syn::Error::new_spanned(
                        &lt.bounds,
                        "#[hermes_op] lifetime parameters cannot have bounds",
                    ));
                }
            }
            GenericParam::Type(_) | GenericParam::Const(_) => {
                return Err(syn::Error::new_spanned(
                    param,
                    "#[hermes_op] functions cannot be generic over types or \
                     constants (one lifetime parameter is allowed)",
                ));
            }
        }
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

    // The lifetime of the runtime inside `__invoke`: the user's lifetime
    // parameter when there is one, so their parameter types stay valid.
    let ms = Span::mixed_site();
    let generics = &sig.generics;
    let rt_lt = match sig.generics.lifetimes().next() {
        Some(def) => def.lifetime.clone(),
        None => Lifetime::new("'__rt", ms),
    };

    // Every local the expansion introduces uses a mixed-site span, so it can
    // neither shadow nor be shadowed by the user's parameters. Internal names
    // also get a `__` prefix, since a mixed-site span does not stop an
    // identifier pattern from resolving to a const or unit struct in scope.
    let local = |name: &str| Ident::new(&format!("__{name}"), ms);
    let raw_rt = local("rt");
    let rt = Ident::new("rt", ms);
    let obj = Ident::new("obj", ms);
    let this = local("this");
    let args_ptr = local("args");
    let argc = local("argc");
    let user_data = local("user_data");
    let cursor = local("cursor");
    let f = local("f");
    let body = local("body");

    // Spanned at the return type, so a type that cannot be returned is
    // reported there.
    let ret_span = match output {
        ReturnType::Default => Span::call_site(),
        ReturnType::Type(_, ty) => ty.span(),
    };
    let into_ret = quote_spanned! {ret_span=>
        <_ as ::rusty_hermes::__private::IntoJsRet<#rt_lt>>::into_ret
    };

    // `call` keeps the user's parameter names, for rustdoc.
    let call_params = &param_names;
    let arg_locals: Vec<Ident> = (0..param_names.len())
        .map(|i| local(&format!("arg{i}")))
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
            pub fn call #generics (#(#call_params: #param_types),*) #output {
                // The body lives in a nested function named like the op, so a
                // recursive op can call itself by name. It is declared in an
                // inner block so that it does not shadow a parameter that has
                // the op's name.
                let #body = {
                    #(#body_attrs)*
                    #[allow(clippy::too_many_arguments)]
                    fn #fn_name #generics (#inputs) #output #block
                    #fn_name
                };
                #body(#(#call_params),*)
            }

            /// Convert the receiver and arguments, run the op and convert
            /// its result.
            #[allow(deprecated, unused_mut)]
            fn __invoke<#rt_lt>(
                #raw_rt: &#rt_lt ::rusty_hermes::Runtime,
                #this: &::rusty_hermes::Value<#rt_lt>,
                #args_ptr: &[::rusty_hermes::Value<#rt_lt>],
            ) -> ::rusty_hermes::Result<::rusty_hermes::Value<#rt_lt>> {
                let mut #cursor = ::rusty_hermes::__private::OpArgs::new(#raw_rt, #this, #args_ptr);
                #(
                    let #arg_locals = <#param_types as ::rusty_hermes::__private::FromJsArg<#rt_lt>>::from_arg(
                        &mut #cursor,
                    )?;
                )*
                #into_ret(Self::call(#(#arg_locals),*), #raw_rt)
            }

            /// The number of JavaScript arguments the op takes: `&Runtime`
            /// and `This<T>` parameters take none.
            #[allow(deprecated)]
            fn __arity<#rt_lt>() -> u32 {
                0 #(+ <#param_types as ::rusty_hermes::__private::FromJsArg<#rt_lt>>::ARGS)*
            }

            #[allow(deprecated)]
            unsafe extern "C" fn __trampoline(
                #raw_rt: *mut ::rusty_hermes::__private::HermesRt,
                #this: *const ::rusty_hermes::__private::HermesValue,
                #args_ptr: *const ::rusty_hermes::__private::HermesValue,
                #argc: usize,
                #user_data: *mut ::std::ffi::c_void,
            ) -> ::rusty_hermes::__private::HermesValue {
                unsafe {
                    ::rusty_hermes::__private::call_op(#raw_rt, #this, #args_ptr, #argc, Self::__invoke)
                }
            }

            /// Create this op as a JS [`Function`](::rusty_hermes::Function).
            #(#deprecated_attrs)*
            #[allow(deprecated)]
            pub fn create(#rt: &::rusty_hermes::Runtime) -> ::rusty_hermes::Result<::rusty_hermes::Function<'_>> {
                ::rusty_hermes::__private::create_op(#rt, Self::NAME, Self::__arity(), Self::__trampoline)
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
