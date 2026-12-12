use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::{Data, DeriveInput, spanned::Spanned};

use crate::attr::{ContainerAttrs, DefaultValue, NamedField, Shape, parse_variants};
use crate::into_js::impl_generics_with_rt;

pub fn expand(input: &DeriveInput) -> TokenStream {
    match try_expand(input) {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    }
}

fn try_expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let generics = impl_generics_with_rt(input, quote!(::rusty_hermes::FromJs<'rt>));
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let container = ContainerAttrs::parse(&input.attrs)?;

    let body = match &input.data {
        Data::Struct(data) => {
            let shape = Shape::parse(&data.fields, container.rename_all)?;
            construct(&quote!(Self), &shape, &quote!(value))
        }
        Data::Enum(data) => expand_enum(data, &container)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "FromJs cannot be derived for unions",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics ::rusty_hermes::FromJs<'rt> for #name #ty_generics #where_clause {
            fn from_js(rt: &'rt ::rusty_hermes::Runtime, value: &::rusty_hermes::Value<'rt>) -> ::rusty_hermes::Result<Self> {
                #body
            }
        }
    })
}

/// An expression of type `Result<Self>` that builds `path` (`Self` or
/// `Self::Variant`) from `value`, an expression of type `&Value`.
fn construct(path: &TokenStream, shape: &Shape, value: &TokenStream) -> TokenStream {
    match shape {
        Shape::Named(fields) => {
            let inits = fields.iter().map(field_init);
            quote! {{
                let __obj = #value.duplicate().into_object()?;
                ::core::result::Result::Ok(#path { #(#inits)* })
            }}
        }
        Shape::Newtype => quote! {
            ::core::result::Result::Ok(#path(::rusty_hermes::FromJs::from_js(rt, #value)?))
        },
        Shape::Tuple(len) => {
            let elems = (0..*len).map(|i| {
                quote! { ::rusty_hermes::FromJs::from_js(rt, &__arr.get(#i)?)?, }
            });
            quote! {{
                let __arr = #value.duplicate().into_array()?;
                ::core::result::Result::Ok(#path(#(#elems)*))
            }}
        }
        Shape::Unit => quote! { ::core::result::Result::Ok(#path) },
    }
}

/// `ident: <value>,` for one field, read from the object `__obj`.
fn field_init(field: &NamedField) -> TokenStream {
    let ident = field.ident;
    let key = &field.key;
    let default = field.default.as_ref().map(|d| default_expr(field, d));
    let value = match default {
        Some(default) if field.skip => default,
        Some(default) => quote! {{
            let __v = __obj.get(#key)?;
            if __v.is_undefined() {
                #default
            } else {
                ::rusty_hermes::FromJs::from_js(rt, &__v)?
            }
        }},
        None => quote! { ::rusty_hermes::FromJs::from_js(rt, &__obj.get(#key)?)? },
    };
    quote! { #ident: #value, }
}

fn default_expr(field: &NamedField, default: &DefaultValue) -> TokenStream {
    let ty = field.ty;
    match default {
        // Spanned so that a missing `Default` impl points at the field's type.
        DefaultValue::Trait => {
            quote_spanned! { ty.span()=> <#ty as ::core::default::Default>::default() }
        }
        DefaultValue::Path(path) => quote_spanned! { path.span()=> #path() },
    }
}

fn expand_enum(data: &syn::DataEnum, container: &ContainerAttrs) -> syn::Result<TokenStream> {
    let variants = parse_variants(&data.variants, container)?;
    let (units, others): (Vec<_>, Vec<_>) = variants
        .iter()
        .partition(|v| matches!(v.shape, Shape::Unit));

    let unit_arms = units.iter().map(|v| {
        let ident = v.ident;
        let name = &v.name;
        quote! { #name => ::core::result::Result::Ok(Self::#ident), }
    });
    let object_arms = others.iter().map(|v| {
        let ident = v.ident;
        let name = &v.name;
        let build = construct(&quote!(Self::#ident), &v.shape, &quote!(&__payload));
        quote! { #name => #build, }
    });

    let string_branch = (!units.is_empty()).then(|| {
        quote! {
            ::rusty_hermes::ValueKind::String => {
                let __name = value.duplicate().into_string()?.to_rust_string()?;
                match __name.as_str() {
                    #(#unit_arms)*
                    other => ::core::result::Result::Err(::rusty_hermes::Error::RuntimeError(
                        ::std::format!("unknown variant: {}", other)
                    )),
                }
            }
        }
    });

    // Only own enumerable string keys count (`Object::keys`), so properties
    // inherited from a polluted prototype cannot select a variant.
    let object_branch = (!others.is_empty()).then(|| {
        quote! {
            ::rusty_hermes::ValueKind::Object => {
                let __obj = value.duplicate().into_object()?;
                let __names = __obj.keys()?;
                let __count = __names.len()?;
                if __count != 1 {
                    return ::core::result::Result::Err(::rusty_hermes::Error::RuntimeError(
                        ::std::format!("expected object with exactly 1 key for enum, got {}", __count)
                    ));
                }
                let __key = __names.get(0)?;
                let __payload = __obj.get_with_value(&__key)?;
                let __name = __key.into_string()?.to_rust_string()?;
                match __name.as_str() {
                    #(#object_arms)*
                    other => ::core::result::Result::Err(::rusty_hermes::Error::RuntimeError(
                        ::std::format!("unknown variant: {}", other)
                    )),
                }
            }
        }
    });

    // Name only the kinds of value this enum accepts.
    let expected = match (units.is_empty(), others.is_empty()) {
        (false, false) => "string or object (enum)",
        (false, true) => "string (enum)",
        (true, false) => "object (enum)",
        (true, true) => "nothing (enum has no variants)",
    };

    Ok(quote! {
        match value.kind() {
            #string_branch
            #object_branch
            _ => ::core::result::Result::Err(::rusty_hermes::Error::TypeError {
                expected: #expected,
                got: value.kind().name(),
            }),
        }
    })
}
