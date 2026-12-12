use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields};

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
    let name = &input.ident;
    let generics = impl_generics_with_rt(input, quote!(::rusty_hermes::IntoJs<'rt>));
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let (_, ty_generics, _) = input.generics.split_for_impl();

    let body = match &input.data {
        Data::Struct(data) => expand_struct(&data.fields),
        Data::Enum(data) => expand_enum(data),
        Data::Union(_) => {
            return syn::Error::new_spanned(input, "IntoJs cannot be derived for unions")
                .to_compile_error();
        }
    };

    quote! {
        impl #impl_generics ::rusty_hermes::IntoJs<'rt> for #name #ty_generics #where_clause {
            fn into_js(self, rt: &'rt ::rusty_hermes::Runtime) -> ::rusty_hermes::Result<::rusty_hermes::Value<'rt>> {
                #body
            }
        }
    }
}

fn expand_struct(fields: &Fields) -> TokenStream {
    match fields {
        Fields::Named(named) => {
            let field_sets: Vec<_> = named
                .named
                .iter()
                .map(|f| {
                    let ident = f.ident.as_ref().unwrap();
                    let key = crate::js_name(ident);
                    quote! {
                        obj.set(#key, ::rusty_hermes::IntoJs::into_js(self.#ident, rt)?)?;
                    }
                })
                .collect();
            quote! {
                let obj = ::rusty_hermes::Object::new(rt)?;
                #(#field_sets)*
                Ok(obj.into())
            }
        }
        Fields::Unnamed(unnamed) => {
            if unnamed.unnamed.len() == 1 {
                // Newtype struct: transparent
                quote! {
                    ::rusty_hermes::IntoJs::into_js(self.0, rt)
                }
            } else {
                // Tuple struct: array
                let sets: Vec<_> = unnamed
                    .unnamed
                    .iter()
                    .enumerate()
                    .map(|(i, _)| {
                        let idx = syn::Index::from(i);
                        quote! {
                            arr.set(#i, ::rusty_hermes::IntoJs::into_js(self.#idx, rt)?)?;
                        }
                    })
                    .collect();
                let len = unnamed.unnamed.len();
                quote! {
                    let arr = ::rusty_hermes::Array::new(rt, #len)?;
                    #(#sets)*
                    Ok(arr.into())
                }
            }
        }
        Fields::Unit => {
            quote! { Ok(::rusty_hermes::Value::null(rt)) }
        }
    }
}

fn expand_enum(data: &syn::DataEnum) -> TokenStream {
    let arms: Vec<_> = data
        .variants
        .iter()
        .map(|variant| {
            let vname = &variant.ident;
            let vname_str = crate::js_name(vname);
            match &variant.fields {
                Fields::Unit => {
                    quote! {
                        Self::#vname => {
                            ::rusty_hermes::IntoJs::into_js(#vname_str, rt)
                        }
                    }
                }
                Fields::Named(named) => {
                    let field_idents: Vec<_> = named
                        .named
                        .iter()
                        .map(|f| f.ident.as_ref().unwrap())
                        .collect();
                    // Bind fields to generated names so a field called `rt`,
                    // `inner` or `outer` cannot shadow the expansion's locals.
                    let bindings: Vec<_> = (0..field_idents.len())
                        .map(|i| quote::format_ident!("__field{}", i))
                        .collect();
                    let field_sets: Vec<_> = field_idents
                        .iter()
                        .zip(&bindings)
                        .map(|(ident, binding)| {
                            let key = crate::js_name(ident);
                            quote! {
                                inner.set(#key, ::rusty_hermes::IntoJs::into_js(#binding, rt)?)?;
                            }
                        })
                        .collect();
                    quote! {
                        Self::#vname { #(#field_idents: #bindings),* } => {
                            let inner = ::rusty_hermes::Object::new(rt)?;
                            #(#field_sets)*
                            let outer = ::rusty_hermes::Object::new(rt)?;
                            outer.set(#vname_str, inner)?;
                            Ok(outer.into())
                        }
                    }
                }
                Fields::Unnamed(unnamed) => {
                    if unnamed.unnamed.len() == 1 {
                        // Newtype variant: {"Variant": value}
                        quote! {
                            Self::#vname(v) => {
                                let payload = ::rusty_hermes::IntoJs::into_js(v, rt)?;
                                let outer = ::rusty_hermes::Object::new(rt)?;
                                outer.set(#vname_str, payload)?;
                                Ok(outer.into())
                            }
                        }
                    } else {
                        // Tuple variant: {"Variant": [a, b, ...]}
                        let field_names: Vec<_> = (0..unnamed.unnamed.len())
                            .map(|i| {
                                syn::Ident::new(&format!("f{i}"), proc_macro2::Span::call_site())
                            })
                            .collect();
                        let sets: Vec<_> = field_names
                            .iter()
                            .enumerate()
                            .map(|(i, f)| {
                                quote! {
                                    arr.set(#i, ::rusty_hermes::IntoJs::into_js(#f, rt)?)?;
                                }
                            })
                            .collect();
                        let len = unnamed.unnamed.len();
                        quote! {
                            Self::#vname(#(#field_names),*) => {
                                let arr = ::rusty_hermes::Array::new(rt, #len)?;
                                #(#sets)*
                                let outer = ::rusty_hermes::Object::new(rt)?;
                                outer.set(#vname_str, arr)?;
                                Ok(outer.into())
                            }
                        }
                    }
                }
            }
        })
        .collect();

    quote! {
        match self {
            #(#arms)*
        }
    }
}
