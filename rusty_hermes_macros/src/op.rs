use proc_macro2::TokenStream;
use quote::quote;
use syn::{FnArg, ItemFn, LitStr, Pat, Token, parse::Parse, parse::ParseStream};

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

pub fn expand(args: &OpArgs, func: &ItemFn) -> syn::Result<TokenStream> {
    let sig = &func.sig;
    let fn_name = &sig.ident;

    if sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            sig.asyncness,
            "#[hermes_op] functions cannot be async",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "#[hermes_op] functions cannot be generic",
        ));
    }

    let js_name = args.name.clone().unwrap_or_else(|| fn_name.to_string());
    let struct_name = fn_name.clone();
    let vis = &func.vis;
    let block = &func.block;
    let attrs = &func.attrs;
    let output = &sig.output;
    let inputs = &sig.inputs;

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
                Pat::Ident(pat_ident) => {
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

    // Generate per-arg extraction code.
    let arg_extractions: Vec<TokenStream> = param_names
        .iter()
        .zip(param_types.iter())
        .enumerate()
        .map(|(i, (name, ty))| {
            quote! {
                let #name = match <#ty as ::rusty_hermes::__private::FromJsArg>::from_arg(
                    __rt,
                    __args_slice.get(#i).unwrap_or(&__undef),
                ) {
                    Ok(v) => v,
                    Err(e) => return ::rusty_hermes::__private::throw_error(__rt, &e),
                };
            }
        })
        .collect();

    let call_args = &param_names;

    Ok(quote! {
        #[allow(non_camel_case_types)]
        #vis struct #struct_name;

        impl #struct_name {
            /// The name of this op in JavaScript.
            pub const NAME: &'static str = #js_name;

            /// The Rust implementation of this op.
            #(#attrs)*
            #[allow(clippy::too_many_arguments)]
            pub fn call(#inputs) #output #block

            unsafe extern "C" fn __trampoline(
                __rt: *mut ::rusty_hermes::__private::HermesRt,
                __this: *const ::rusty_hermes::__private::HermesValue,
                __args: *const ::rusty_hermes::__private::HermesValue,
                __argc: usize,
                __user_data: *mut ::std::ffi::c_void,
            ) -> ::rusty_hermes::__private::HermesValue {
                let __args_slice = unsafe {
                    ::rusty_hermes::__private::borrow_args(__args, __argc)
                };
                let __undef = ::rusty_hermes::__private::undefined_value();
                let __result = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {
                    #(#arg_extractions)*
                    match unsafe { ::rusty_hermes::__private::IntoJsRet::into_ret(
                        Self::call(#(#call_args),*),
                        __rt,
                    ) } {
                        Ok(v) => v,
                        Err(e) => unsafe { ::rusty_hermes::__private::throw_error(__rt, &e) },
                    }
                }));
                match __result {
                    Ok(v) => v,
                    Err(payload) => unsafe { ::rusty_hermes::__private::throw_panic(__rt, payload) },
                }
            }

            /// Create this op as a JS [`Function`](::rusty_hermes::Function).
            pub fn create(rt: &::rusty_hermes::Runtime) -> ::rusty_hermes::Result<::rusty_hermes::Function<'_>> {
                ::rusty_hermes::__private::create_op(rt, Self::NAME, #param_count, Self::__trampoline)
            }

            /// Register this op on the global object.
            pub fn register(rt: &::rusty_hermes::Runtime) -> ::rusty_hermes::Result<()> {
                let f = Self::create(rt)?;
                rt.global().set(Self::NAME, f)
            }

            /// Register this op as a property of `obj`.
            pub fn register_on(obj: &::rusty_hermes::Object<'_>) -> ::rusty_hermes::Result<()> {
                let f = Self::create(obj.runtime())?;
                obj.set(Self::NAME, f)
            }
        }
    })
}
