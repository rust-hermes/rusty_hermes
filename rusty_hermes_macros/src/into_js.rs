use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput};

use crate::attr::{ContainerAttrs, Shape, parse_variants};

/// Build generics for `impl<'rt, ...> Trait<'rt> for Type<...>`, adding the
/// `'rt` lifetime in front of the type's own generics and requiring every type
/// parameter to implement `bound` (like serde's derives do).
pub(crate) fn impl_generics_with_rt(input: &DeriveInput, bound: TokenStream) -> syn::Generics {
    let mut generics = input.generics.clone();
    for param in generics.params.iter_mut() {
        if let syn::GenericParam::Type(tp) = param {
            tp.bounds.push(syn::parse_quote!(#bound));
        }
    }
    generics.params.insert(0, syn::parse_quote!('rt));
    generics
}

pub fn expand(input: &DeriveInput) -> TokenStream {
    match try_expand(input) {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    }
}

fn try_expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let generics = impl_generics_with_rt(input, quote!(::rusty_hermes::IntoJs<'rt>));
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let container = ContainerAttrs::parse(&input.attrs)?;

    let body = match &input.data {
        Data::Struct(data) => {
            let shape = Shape::parse(&data.fields, container.rename_all)?;
            let pattern = destructure(&quote!(Self), &shape);
            let build = match shape {
                Shape::Unit => {
                    quote! { ::core::result::Result::Ok(::rusty_hermes::Value::null(rt)) }
                }
                _ => build(&shape),
            };
            quote! {
                let #pattern = self;
                #build
            }
        }
        Data::Enum(data) => {
            let arms = parse_variants(&data.variants, &container)?
                .into_iter()
                .map(|v| {
                    let ident = v.ident;
                    let name = &v.name;
                    let pattern = destructure(&quote!(Self::#ident), &v.shape);
                    let build = match v.shape {
                        // Unit variants are strings, the others `{name: payload}`.
                        Shape::Unit => quote! { ::rusty_hermes::IntoJs::into_js(#name, rt) },
                        _ => {
                            let payload = build(&v.shape);
                            quote! {{
                                let __payload = #payload?;
                                let __outer = ::rusty_hermes::Object::new(rt)?;
                                __outer.set(#name, __payload)?;
                                ::core::result::Result::Ok(__outer.into())
                            }}
                        }
                    };
                    quote! { #pattern => #build, }
                });
            quote! {
                match self {
                    #(#arms)*
                }
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "IntoJs cannot be derived for unions",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics ::rusty_hermes::IntoJs<'rt> for #name #ty_generics #where_clause {
            fn into_js(self, rt: &'rt ::rusty_hermes::Runtime) -> ::rusty_hermes::Result<::rusty_hermes::Value<'rt>> {
                #body
            }
        }
    })
}

/// The name a destructuring pattern binds field `i` to. Generated names, so
/// that a field called `rt` cannot shadow the expansion's locals.
fn binding(i: usize) -> syn::Ident {
    format_ident!("__field{}", i)
}

/// A pattern for `path` (`Self` or `Self::Variant`) that moves every field
/// that is not skipped into `binding(i)`.
fn destructure(path: &TokenStream, shape: &Shape) -> TokenStream {
    match shape {
        Shape::Named(fields) => {
            let bound = fields
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.skip)
                .map(|(i, f)| {
                    let ident = f.ident;
                    let b = binding(i);
                    quote! { #ident: #b, }
                });
            quote! { #path { #(#bound)* .. } }
        }
        Shape::Newtype => {
            let b = binding(0);
            quote! { #path(#b) }
        }
        Shape::Tuple(len) => {
            let bs = (0..*len).map(binding);
            quote! { #path(#(#bs),*) }
        }
        Shape::Unit => path.clone(),
    }
}

/// An expression of type `Result<Value>` for the fields bound by
/// `destructure` (not for `Shape::Unit`, which structs and enums map
/// differently).
fn build(shape: &Shape) -> TokenStream {
    match shape {
        Shape::Named(fields) => {
            let sets = fields
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.skip)
                .map(|(i, f)| {
                    let key = &f.key;
                    let b = binding(i);
                    quote! { __obj.set(#key, ::rusty_hermes::IntoJs::into_js(#b, rt)?)?; }
                });
            quote! {{
                let __obj = ::rusty_hermes::Object::new(rt)?;
                #(#sets)*
                ::core::result::Result::<::rusty_hermes::Value<'rt>, ::rusty_hermes::Error>::Ok(__obj.into())
            }}
        }
        Shape::Newtype => {
            let b = binding(0);
            quote! { ::rusty_hermes::IntoJs::into_js(#b, rt) }
        }
        Shape::Tuple(len) => {
            let sets = (0..*len).map(|i| {
                let b = binding(i);
                quote! { __arr.set(#i, ::rusty_hermes::IntoJs::into_js(#b, rt)?)?; }
            });
            quote! {{
                let __arr = ::rusty_hermes::Array::new(rt, #len)?;
                #(#sets)*
                ::core::result::Result::<::rusty_hermes::Value<'rt>, ::rusty_hermes::Error>::Ok(__arr.into())
            }}
        }
        Shape::Unit => unreachable!("unit shapes are handled by the caller"),
    }
}
