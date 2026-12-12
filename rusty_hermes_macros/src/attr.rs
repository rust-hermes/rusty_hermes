//! `#[hermes(...)]` attributes of the `IntoJs` / `FromJs` derives, and the
//! field model both derives generate code from.

use std::collections::HashMap;

use syn::{Attribute, Fields, Ident, LitStr, Type, Variant};

/// A `rename_all` rule (the same names and behaviour as serde's).
#[derive(Clone, Copy)]
pub enum RenameRule {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

const RENAME_RULES: &[(&str, RenameRule)] = &[
    ("lowercase", RenameRule::Lower),
    ("UPPERCASE", RenameRule::Upper),
    ("PascalCase", RenameRule::Pascal),
    ("camelCase", RenameRule::Camel),
    ("snake_case", RenameRule::Snake),
    ("SCREAMING_SNAKE_CASE", RenameRule::ScreamingSnake),
    ("kebab-case", RenameRule::Kebab),
    ("SCREAMING-KEBAB-CASE", RenameRule::ScreamingKebab),
];

impl RenameRule {
    fn parse(lit: &LitStr) -> syn::Result<Self> {
        let value = lit.value();
        RENAME_RULES
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, rule)| *rule)
            .ok_or_else(|| {
                let names: Vec<_> = RENAME_RULES.iter().map(|(n, _)| *n).collect();
                syn::Error::new(
                    lit.span(),
                    format!(
                        "unknown rename_all rule `{value}`, expected one of: {}",
                        names.join(", ")
                    ),
                )
            })
    }

    /// Rename a variant name, written in PascalCase in Rust.
    pub fn apply_to_variant(self, variant: &str) -> String {
        match self {
            RenameRule::Pascal => variant.to_owned(),
            RenameRule::Lower => variant.to_ascii_lowercase(),
            RenameRule::Upper => variant.to_ascii_uppercase(),
            RenameRule::Camel => {
                let mut chars = variant.chars();
                match chars.next() {
                    Some(first) => first.to_lowercase().chain(chars).collect(),
                    None => String::new(),
                }
            }
            RenameRule::Snake => {
                let mut snake = String::new();
                for (i, ch) in variant.char_indices() {
                    if i > 0 && ch.is_uppercase() {
                        snake.push('_');
                    }
                    snake.extend(ch.to_lowercase());
                }
                snake
            }
            RenameRule::ScreamingSnake => RenameRule::Snake
                .apply_to_variant(variant)
                .to_ascii_uppercase(),
            RenameRule::Kebab => RenameRule::Snake
                .apply_to_variant(variant)
                .replace('_', "-"),
            RenameRule::ScreamingKebab => RenameRule::ScreamingSnake
                .apply_to_variant(variant)
                .replace('_', "-"),
        }
    }

    /// Rename a field name, written in snake_case in Rust.
    pub fn apply_to_field(self, field: &str) -> String {
        match self {
            RenameRule::Lower | RenameRule::Snake => field.to_owned(),
            RenameRule::Upper | RenameRule::ScreamingSnake => field.to_ascii_uppercase(),
            RenameRule::Pascal => {
                let mut pascal = String::new();
                let mut capitalize = true;
                for ch in field.chars() {
                    if ch == '_' {
                        capitalize = true;
                    } else if capitalize {
                        pascal.extend(ch.to_uppercase());
                        capitalize = false;
                    } else {
                        pascal.push(ch);
                    }
                }
                pascal
            }
            RenameRule::Camel => {
                let pascal = RenameRule::Pascal.apply_to_field(field);
                let mut chars = pascal.chars();
                match chars.next() {
                    Some(first) => first.to_lowercase().chain(chars).collect(),
                    None => String::new(),
                }
            }
            RenameRule::Kebab => field.replace('_', "-"),
            RenameRule::ScreamingKebab => field.to_ascii_uppercase().replace('_', "-"),
        }
    }
}

/// Calls `f` for each item of every `#[hermes(...)]` attribute.
fn for_each_hermes_meta(
    attrs: &[Attribute],
    mut f: impl FnMut(&syn::meta::ParseNestedMeta) -> syn::Result<()>,
) -> syn::Result<()> {
    for attr in attrs.iter().filter(|a| a.path().is_ident("hermes")) {
        attr.parse_nested_meta(|meta| f(&meta))?;
    }
    Ok(())
}

/// Store `value` in `slot`, rejecting a second occurrence of the attribute.
fn set_once<T>(
    slot: &mut Option<T>,
    meta: &syn::meta::ParseNestedMeta,
    name: &str,
    value: T,
) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error(format!("duplicate `{name}` attribute")));
    }
    *slot = Some(value);
    Ok(())
}

/// The `#[hermes(...)]` attributes, as tokens for `Error::new_spanned`, so
/// that an error about a combination of attributes underlines all of them.
fn hermes_attr_tokens(attrs: &[Attribute]) -> proc_macro2::TokenStream {
    let attrs = attrs.iter().filter(|a| a.path().is_ident("hermes"));
    quote::quote!(#(#attrs)*)
}

fn unknown(meta: &syn::meta::ParseNestedMeta, allowed: &str) -> syn::Error {
    let path = meta
        .path
        .get_ident()
        .map(|i| i.to_string())
        .unwrap_or_else(|| "?".into());
    meta.error(format!(
        "unknown hermes attribute `{path}`, expected {allowed}"
    ))
}

/// Attributes on the struct or enum itself.
#[derive(Default)]
pub struct ContainerAttrs {
    /// For structs it renames the fields, for enums the variants.
    pub rename_all: Option<RenameRule>,
}

impl ContainerAttrs {
    pub fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut rename_all = None;
        for_each_hermes_meta(attrs, |meta| {
            if meta.path.is_ident("rename_all") {
                let rule = RenameRule::parse(&meta.value()?.parse()?)?;
                set_once(&mut rename_all, meta, "rename_all", rule)
            } else {
                Err(unknown(meta, "`rename_all`"))
            }
        })?;
        Ok(ContainerAttrs { rename_all })
    }
}

/// Attributes on an enum variant.
struct VariantAttrs {
    rename: Option<String>,
    /// Renames the fields of a struct variant.
    rename_all: Option<RenameRule>,
}

impl VariantAttrs {
    fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut rename = None;
        let mut rename_all = None;
        for_each_hermes_meta(attrs, |meta| {
            if meta.path.is_ident("rename") {
                let lit: LitStr = meta.value()?.parse()?;
                set_once(&mut rename, meta, "rename", lit.value())
            } else if meta.path.is_ident("rename_all") {
                let rule = RenameRule::parse(&meta.value()?.parse()?)?;
                set_once(&mut rename_all, meta, "rename_all", rule)
            } else {
                Err(unknown(meta, "`rename` or `rename_all`"))
            }
        })?;
        Ok(VariantAttrs { rename, rename_all })
    }
}

/// How a missing field gets its value in `FromJs`.
pub enum DefaultValue {
    /// `Default::default()`.
    Trait,
    /// A function called with no arguments.
    Path(syn::ExprPath),
}

/// Attributes on a field.
#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    default: Option<DefaultValue>,
    skip: bool,
}

impl FieldAttrs {
    fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut rename = None;
        let mut default = None;
        let mut skip = None;
        for_each_hermes_meta(attrs, |meta| {
            if meta.path.is_ident("rename") {
                let lit: LitStr = meta.value()?.parse()?;
                set_once(&mut rename, meta, "rename", lit.value())
            } else if meta.path.is_ident("default") {
                let value = if meta.input.peek(syn::Token![=]) {
                    let lit: LitStr = meta.value()?.parse()?;
                    let path = lit.parse().map_err(|_| {
                        syn::Error::new(
                            lit.span(),
                            "expected the path of a function, as in `default = \"path::to::f\"`",
                        )
                    })?;
                    DefaultValue::Path(path)
                } else {
                    DefaultValue::Trait
                };
                set_once(&mut default, meta, "default", value)
            } else if meta.path.is_ident("skip") {
                set_once(&mut skip, meta, "skip", ())
            } else {
                Err(unknown(meta, "`rename`, `default` or `skip`"))
            }
        })?;
        Ok(FieldAttrs {
            rename,
            default,
            skip: skip.is_some(),
        })
    }

    fn is_empty(&self) -> bool {
        self.rename.is_none() && self.default.is_none() && !self.skip
    }
}

/// A named field, after its attributes have been applied.
pub struct NamedField<'a> {
    pub ident: &'a Ident,
    pub ty: &'a Type,
    /// The JS property name.
    pub key: String,
    /// Not converted in either direction; `FromJs` fills it with `default`.
    pub skip: bool,
    /// For skipped fields always set (defaulting to `Default::default()`).
    pub default: Option<DefaultValue>,
}

/// The fields of a struct or of an enum variant.
pub enum Shape<'a> {
    /// `{ a, b }`: a JS object.
    Named(Vec<NamedField<'a>>),
    /// `(T)`: the inner value itself.
    Newtype,
    /// `(A, B, ...)`: a JS array.
    Tuple(usize),
    /// No fields.
    Unit,
}

impl<'a> Shape<'a> {
    pub fn parse(fields: &'a Fields, rename_all: Option<RenameRule>) -> syn::Result<Self> {
        match fields {
            Fields::Named(named) => {
                let mut seen = HashMap::new();
                let mut out = Vec::new();
                for field in &named.named {
                    let ident = field.ident.as_ref().unwrap();
                    let attrs = FieldAttrs::parse(&field.attrs)?;
                    let key = match (&attrs.rename, rename_all) {
                        (Some(name), _) => name.clone(),
                        (None, Some(rule)) => rule.apply_to_field(&crate::js_name(ident)),
                        (None, None) => crate::js_name(ident),
                    };
                    if attrs.skip && attrs.rename.is_some() {
                        return Err(syn::Error::new_spanned(
                            hermes_attr_tokens(&field.attrs),
                            "`skip` and `rename` cannot be combined: a skipped field has no JS name",
                        ));
                    }
                    if !attrs.skip
                        && let Some(first) = seen.insert(key.clone(), ident)
                    {
                        return Err(syn::Error::new(
                            ident.span(),
                            format!("fields `{first}` and `{ident}` both use the JS name {key:?}"),
                        ));
                    }
                    let default = match attrs.default {
                        None if attrs.skip => Some(DefaultValue::Trait),
                        d => d,
                    };
                    out.push(NamedField {
                        ident,
                        ty: &field.ty,
                        key,
                        skip: attrs.skip,
                        default,
                    });
                }
                Ok(Shape::Named(out))
            }
            Fields::Unnamed(unnamed) => {
                for field in &unnamed.unnamed {
                    if !FieldAttrs::parse(&field.attrs)?.is_empty() {
                        return Err(syn::Error::new_spanned(
                            hermes_attr_tokens(&field.attrs),
                            "hermes field attributes are only supported on named fields",
                        ));
                    }
                }
                Ok(match unnamed.unnamed.len() {
                    1 => Shape::Newtype,
                    n => Shape::Tuple(n),
                })
            }
            Fields::Unit => Ok(Shape::Unit),
        }
    }
}

/// An enum variant, after its attributes have been applied.
pub struct EnumVariant<'a> {
    pub ident: &'a Ident,
    /// The JS name: the string of a unit variant, the key of the others.
    pub name: String,
    pub shape: Shape<'a>,
}

/// Parse the variants of an enum, checking that their JS names are unique.
pub fn parse_variants<'a>(
    variants: impl IntoIterator<Item = &'a Variant>,
    container: &ContainerAttrs,
) -> syn::Result<Vec<EnumVariant<'a>>> {
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    for variant in variants {
        let attrs = VariantAttrs::parse(&variant.attrs)?;
        let ident = &variant.ident;
        let name = match (attrs.rename, container.rename_all) {
            (Some(name), _) => name,
            (None, Some(rule)) => rule.apply_to_variant(&crate::js_name(ident)),
            (None, None) => crate::js_name(ident),
        };
        if attrs.rename_all.is_some() && !matches!(variant.fields, Fields::Named(_)) {
            return Err(syn::Error::new_spanned(
                hermes_attr_tokens(&variant.attrs),
                "`rename_all` on a variant renames its fields and needs a struct variant",
            ));
        }
        if let Some(first) = seen.insert(name.clone(), ident) {
            return Err(syn::Error::new(
                ident.span(),
                format!("variants `{first}` and `{ident}` both use the JS name {name:?}"),
            ));
        }
        let shape = Shape::parse(&variant.fields, attrs.rename_all)?;
        out.push(EnumVariant { ident, name, shape });
    }
    Ok(out)
}
