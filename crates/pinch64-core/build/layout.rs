// SPDX-License-Identifier: GPL-3.0-or-later

//! The definitions that decide how `SnapshotState` is laid out in bytes.
//!
//! Postcard writes fields in order without names, so two builds read each
//! other's snapshots correctly only if every type they reach is the same.
//! Starting from one type, this follows the names in serialized fields, Serde
//! attributes, array lengths and adapters, and renders each definition it
//! finds without documentation, visibility and other attributes.
//!
//! Names are matched without resolving paths. All definitions of a name
//! count, so a change to an unrelated one can refuse a state needlessly, but
//! none is missed. A name that is neither defined here nor in [`KNOWN`] is an
//! error, because its layout could change unnoticed.

use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Attribute, Field, Fields, Ident, Item, UseTree, Visibility,
    punctuated::Punctuated,
    visit::{self, Visit},
};

/// Types from the language and the standard library, whose Serde formats
/// are stable.
const KNOWN: &[&str] = &[
    "Arc",
    "BTreeMap",
    "BTreeSet",
    "Box",
    "Option",
    "Range",
    "RangeInclusive",
    "Result",
    "Vec",
    "VecDeque",
    "bool",
    "i16",
    "i32",
    "i64",
    "i8",
    "u128",
    "u16",
    "u32",
    "u64",
    "u8",
    "usize",
];

#[derive(Default)]
pub struct Definitions {
    found: BTreeMap<String, Vec<Definition>>,
    /// Types that Serde can store only through an adapter.
    plain: BTreeSet<String>,
}

struct Definition {
    /// How the definition reads, as far as the layout depends on it.
    text: String,
    /// Names that must have a format here.
    types: BTreeSet<String>,
    /// Names that must be defined here, as an adapter gives them a format.
    adapted: BTreeSet<String>,
    /// Names that count if they are defined, such as those in an adapter.
    others: BTreeSet<String>,
}

impl Definitions {
    /// Add the definitions of one source file.
    pub fn add(&mut self, source: &str) -> syn::Result<()> {
        syn::parse_file(source)?
            .items
            .iter()
            .try_for_each(|item| self.item(item))
    }

    /// The definitions that `root` reaches, one per line and sorted.
    pub fn reached_from(&self, root: &str) -> Result<String, String> {
        let mut seen = BTreeSet::new();
        let mut lines = BTreeSet::new();
        let mut next = vec![root.to_owned()];
        while let Some(name) = next.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            for definition in self.found.get(&name).into_iter().flatten() {
                let known = |used: &&String| {
                    self.found.contains_key(*used) || KNOWN.contains(&used.as_str())
                };
                let unknown = definition
                    .types
                    .iter()
                    .find(|used| !known(used))
                    .or_else(|| {
                        let mut adapted = definition.adapted.iter();
                        adapted.find(|used| !known(used) && !self.plain.contains(*used))
                    });
                if let Some(used) = unknown {
                    return Err(format!(
                        "`{name}` stores `{used}`, whose format is not known here"
                    ));
                }
                lines.insert(definition.text.as_str());
                let Definition {
                    types,
                    adapted,
                    others,
                    ..
                } = definition;
                next.extend(types.iter().chain(adapted).chain(others).cloned());
            }
        }
        if lines.is_empty() {
            return Err(format!("`{root}` is not defined"));
        }
        Ok(lines.into_iter().flat_map(|line| [line, "\n"]).collect())
    }

    fn define(&mut self, name: &Ident, text: String, used: Used) {
        let of_name = self.found.entry(name.to_string()).or_default();
        of_name.push(Definition {
            text,
            types: used.types.0,
            adapted: used.adapted.0,
            others: used.others.0,
        });
    }

    fn item(&mut self, item: &Item) -> syn::Result<()> {
        let mut used = Used::default();
        match item {
            Item::Struct(item) if serialized(&item.attrs) => {
                let mut item = item.clone();
                item.vis = Visibility::Inherited;
                used.others.keep_layout(&mut item.attrs)?;
                used.fields(&mut item.fields)?;
                used.forget(&item.generics);
                let text = item.to_token_stream().to_string();
                self.define(&item.ident, text, used);
            }
            Item::Enum(item) if serialized(&item.attrs) => {
                let mut item = item.clone();
                item.vis = Visibility::Inherited;
                used.others.keep_layout(&mut item.attrs)?;
                for variant in &mut item.variants {
                    used.others.keep_layout(&mut variant.attrs)?;
                    used.fields(&mut variant.fields)?;
                }
                used.forget(&item.generics);
                let text = item.to_token_stream().to_string();
                self.define(&item.ident, text, used);
            }
            Item::Struct(item) => {
                self.plain.insert(item.ident.to_string());
            }
            Item::Enum(item) => {
                self.plain.insert(item.ident.to_string());
            }
            Item::Type(item) => {
                Types(&mut used.types).visit_type(&item.ty);
                let (name, ty) = (&item.ident, &item.ty);
                self.define(name, quote!(type #name = #ty;).to_string(), used);
            }
            Item::Const(item) if item.ident != "_" && !test_only(&item.attrs) => {
                used.others.visit_expr(&item.expr);
                let (name, ty, value) = (&item.ident, &item.ty, &item.expr);
                let text = quote!(const #name: #ty = #value;).to_string();
                self.define(name, text, used);
            }
            // Serde adapters are modules of functions, and use others.
            Item::Fn(item) if !test_only(&item.attrs) => {
                used.others.visit_item_fn(item);
                let (signature, block) = (&item.sig, &item.block);
                let text = quote!(#signature #block).to_string();
                self.define(&item.sig.ident, text, used);
            }
            Item::Impl(item) => {
                // A hand-written implementation is part of its type.
                if let (Some((path, _)), syn::Type::Path(of)) = (&item.trait_, &*item.self_ty)
                    && let (Some(path), Some(of)) = (path.segments.last(), of.path.segments.last())
                    && (path.ident == "Serialize" || path.ident == "Deserialize")
                {
                    used.others.visit_item_impl(item);
                    let text = item.to_token_stream().to_string();
                    self.define(&of.ident, text, used);
                }
            }
            Item::Mod(item) if !test_only(&item.attrs) => {
                let Some((_, items)) = &item.content else {
                    return Ok(());
                };
                for item in items {
                    self.item(item)?;
                    used.others.visit_item(item);
                }
                let (name, content) = (&item.ident, items);
                let text = quote!(mod #name { #(#content)* }).to_string();
                self.define(name, text, used);
            }
            Item::Use(item) => self.renames(&item.tree),
            _ => {}
        }
        Ok(())
    }

    /// `use a::B as C` makes `C` another name of `B`.
    fn renames(&mut self, tree: &UseTree) {
        match tree {
            UseTree::Path(path) => self.renames(&path.tree),
            UseTree::Group(group) => group.items.iter().for_each(|tree| self.renames(tree)),
            UseTree::Rename(rename) if rename.rename != "_" => {
                let mut used = Used::default();
                used.others.visit_ident(&rename.ident);
                let text = rename.to_token_stream().to_string();
                self.define(&rename.rename, text, used);
            }
            _ => {}
        }
    }
}

/// The names in some syntax.
#[derive(Default)]
struct Names(BTreeSet<String>);

impl Visit<'_> for Names {
    fn visit_ident(&mut self, name: &Ident) {
        self.0.insert(name.to_string());
    }

    // A method is not a definition, but functions can share its name.
    fn visit_expr_method_call(&mut self, call: &syn::ExprMethodCall) {
        self.visit_expr(&call.receiver);
        call.args
            .iter()
            .for_each(|argument| self.visit_expr(argument));
    }
}

/// Adds only the last part of each path, which is what a type is called.
struct Types<'a>(&'a mut Names);

impl Visit<'_> for Types<'_> {
    fn visit_ident(&mut self, name: &Ident) {
        self.0.visit_ident(name);
    }

    fn visit_path(&mut self, path: &syn::Path) {
        if let Some(last) = path.segments.last() {
            visit::visit_path_segment(self, last);
        }
    }
}

impl Names {
    /// Drop the attributes that can't change the layout, and take the names
    /// in the others.
    fn keep_layout(&mut self, attributes: &mut Vec<Attribute>) -> syn::Result<()> {
        attributes.retain(|attribute| {
            attribute.path().is_ident("serde") || attribute.path().is_ident("cfg")
        });
        for attribute in attributes.iter().filter(|a| a.path().is_ident("serde")) {
            attribute.parse_nested_meta(|meta| {
                if meta.input.peek(syn::Token![=]) {
                    let value: syn::LitStr = meta.value()?.parse()?;
                    // Bounds and names of variants are not paths.
                    if let Ok(path) = value.parse::<syn::Path>() {
                        self.visit_path(&path);
                    }
                } else if meta.input.peek(syn::token::Paren) {
                    // `bound(serialize = "…")` and the like
                    let content;
                    syn::parenthesized!(content in meta.input);
                    content.parse::<proc_macro2::TokenStream>()?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// The names in a definition, as [`Definition`] sorts them.
#[derive(Default)]
struct Used {
    types: Names,
    adapted: Names,
    others: Names,
}

impl Used {
    /// Keep the serialized fields and take the names in them.
    fn fields(&mut self, fields: &mut Fields) -> syn::Result<()> {
        match fields {
            Fields::Named(fields) => self.list(&mut fields.named),
            Fields::Unnamed(fields) => self.list(&mut fields.unnamed),
            Fields::Unit => Ok(()),
        }
    }

    fn list(&mut self, list: &mut Punctuated<Field, syn::Token![,]>) -> syn::Result<()> {
        for mut field in std::mem::take(list) {
            let (mut skipped, mut adapted) = (false, false);
            for attribute in field.attrs.iter().filter(|a| a.path().is_ident("serde")) {
                attribute.parse_nested_meta(|meta| {
                    skipped |= meta.path.is_ident("skip");
                    adapted |= meta.path.is_ident("with");
                    if meta.input.peek(syn::Token![=]) {
                        meta.value()?.parse::<syn::LitStr>()?;
                    }
                    Ok(())
                })?;
            }
            if skipped {
                continue;
            }
            field.vis = Visibility::Inherited;
            self.others.keep_layout(&mut field.attrs)?;
            let names = if adapted {
                &mut self.adapted
            } else {
                &mut self.types
            };
            Types(names).visit_type(&field.ty);
            list.push(field);
        }
        Ok(())
    }

    /// Parameters are not definitions.
    fn forget(&mut self, generics: &syn::Generics) {
        for parameter in generics.type_params() {
            let name = parameter.ident.to_string();
            self.types.0.remove(&name);
            self.adapted.0.remove(&name);
        }
    }
}

/// Whether Serde derives this type's format.
fn serialized(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let mut derives = false;
        if attribute.path().is_ident("derive") {
            let _ = attribute.parse_nested_meta(|meta| {
                derives |=
                    meta.path.segments.last().is_some_and(|last| {
                        last.ident == "Serialize" || last.ident == "Deserialize"
                    });
                Ok(())
            });
        }
        derives
    })
}

fn test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let test = |tokens: proc_macro2::TokenStream| {
            let mut tokens = tokens.into_iter();
            tokens.any(|token| token.to_string() == "test")
        };
        attribute.path().is_ident("test")
            || attribute.path().is_ident("cfg")
                && attribute
                    .parse_args_with(|input: syn::parse::ParseStream| {
                        let all = input.peek(syn::Ident) && input.peek2(syn::token::Paren);
                        if all && input.parse::<Ident>()? == "all" {
                            let content;
                            syn::parenthesized!(content in input);
                            return content.parse().map(test);
                        }
                        input.parse().map(test)
                    })
                    .unwrap_or(false)
    })
}
