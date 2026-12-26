// SPDX-License-Identifier: GPL-3.0-or-later

//! The definitions that decide how `SnapshotState` is laid out in bytes.
//!
//! Postcard writes fields in order without names, so two builds read each
//! other's snapshots correctly only if everything that decides the bytes is
//! the same. Starting from one type, this follows the names in serialized
//! fields, array lengths, constants and Serde adapters, and renders each
//! definition it finds, with its file and the imports that lead there.
//!
//! It reads syntax and doesn't resolve paths. Where a name could mean several
//! definitions, all of them count, so an unrelated change can refuse a state
//! needlessly. What it can't follow is an error once the snapshot reaches it:
//! an unknown name, a macro, `cfg`, an associated constant, another Serde
//! attribute, or a call in an adapter outside [`CALLS`]. Extend this module
//! then, or write the code more simply.
//!
//! One gap is left: a type of the crate can have a method with a name in
//! [`CALLS`]. If an adapter calls it, a change to it goes unnoticed.

use quote::{ToTokens, quote};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Attribute, Field, Fields, Ident, Item, UseTree, Visibility,
    punctuated::Punctuated,
    visit::{self, Visit},
};

/// Types, traits and values of the language, the standard library and Serde
/// whose meaning is stable.
const KNOWN: &[&str] = &[
    "Arc",
    "AsRef",
    "BTreeMap",
    "BTreeSet",
    "Box",
    "Deserialize",
    "Deserializer",
    "Err",
    "Error",
    "Formatter",
    "None",
    "Ok",
    "Option",
    "Range",
    "RangeInclusive",
    "Result",
    "Serialize",
    "Serializer",
    "Sized",
    "Some",
    "TryFrom",
    "Vec",
    "VecDeque",
    "Visitor",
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

/// Functions, methods and associated types of the same that adapters use.
const CALLS: &[&str] = &[
    "as_chunks",
    "as_flattened",
    "as_ref",
    "as_slice",
    "clone",
    "collect",
    "collect_seq",
    "deserialize",
    "deserialize_byte_buf",
    "expect",
    "from_be_bytes",
    "into_iter",
    "invalid_length",
    "iter",
    "len",
    "map",
    "map_err",
    "serialize",
    "serialize_bytes",
    "to_be_bytes",
    "to_vec",
    "try_from",
    "try_into",
    "write_str",
];

#[derive(Default)]
pub struct Definitions {
    all: Vec<Definition>,
    named: BTreeMap<String, Vec<usize>>,
    /// The names each file imports, `*` for all, with the original name and
    /// the path.
    imports: BTreeMap<(String, String), Vec<(String, String)>>,
    /// The same for those that others can import again, with the file first.
    exports: BTreeMap<String, Vec<(String, String, String)>>,
    /// Modules with a condition, or that a macro adds items to, by their
    /// path without `.rs`.
    conditional: BTreeSet<String>,
}

struct Definition {
    file: String,
    text: String,
    /// It counts wherever its name is used, as an implementation does.
    anywhere: bool,
    names: Names,
}

/// The names a definition uses.
#[derive(Default)]
struct Names {
    /// Those that must mean something, and whether a path leads there.
    needed: BTreeSet<(String, bool)>,
    /// Those that can also be variables.
    possible: BTreeSet<String>,
    /// Generic parameters, and functions inside the definition.
    own: BTreeSet<String>,
    /// The first thing that can't be followed.
    problem: Option<String>,
}

impl Definitions {
    /// Add the definitions of one source file, named by its path.
    pub fn add(&mut self, file: &str, source: &str) -> syn::Result<()> {
        for item in &syn::parse_file(source)?.items {
            self.item(file, item, false);
        }
        Ok(())
    }

    /// The definitions that `root` reaches, one per line and sorted.
    pub fn reached_from(&self, root: &str) -> Result<String, String> {
        let mut lines = BTreeSet::new();
        let mut next = self.named.get(root).cloned().unwrap_or_default();
        if next.is_empty() {
            return Err(format!("`{root}` is not defined"));
        }
        let mut seen = BTreeSet::new();
        while let Some(index) = next.pop() {
            if !seen.insert(index) {
                continue;
            }
            let Definition {
                file, text, names, ..
            } = &self.all[index];
            let error = |problem: &str| {
                let start: String = text.chars().take(60).collect();
                format!("{file}: {problem}, in `{start}…`")
            };
            if let Some(problem) = &names.problem {
                return Err(error(problem));
            }
            let module = file.trim_end_matches(".rs").trim_end_matches("/mod");
            if self.conditional.iter().any(|outer| {
                let rest = module.strip_prefix(outer.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            }) {
                return Err(error("its file has a `cfg` or a macro that defines items"));
            }
            lines.insert(format!("{file}: {text}\n"));
            for (name, by_path) in &names.needed {
                if names.own.contains(name) {
                    continue;
                }
                let found = self.meaning(file, name, *by_path, &mut lines);
                if found.is_empty() && !KNOWN.contains(&name.as_str()) {
                    return Err(error(&format!("`{name}` is not known here")));
                }
                next.extend(found);
            }
            for name in &names.possible {
                if !names.own.contains(name) {
                    next.extend(self.meaning(file, name, false, &mut lines));
                }
            }
        }
        Ok(lines.into_iter().collect())
    }

    /// What `name` can mean in `file`. The imports that say so join `lines`.
    fn meaning(
        &self,
        file: &str,
        name: &str,
        by_path: bool,
        lines: &mut BTreeSet<String>,
    ) -> Vec<usize> {
        if by_path {
            return self.anywhere(name, lines);
        }
        let named = self.named.get(name).into_iter().flatten().copied();
        let mut found: Vec<_> = named
            .filter(|&index| self.all[index].anywhere || self.all[index].file == file)
            .collect();
        for import in [name, "*"] {
            let key = (file.to_owned(), import.to_owned());
            for (original, path) in self.imports.get(&key).into_iter().flatten() {
                let original = if import == "*" { name } else { original };
                let through = self.anywhere(original, lines);
                if !through.is_empty() {
                    lines.insert(format!("{file}: use {path}\n"));
                }
                found.extend(through);
            }
        }
        found
    }

    /// What `name` can mean at the end of a path, also through the imports
    /// that other modules offer.
    fn anywhere(&self, name: &str, lines: &mut BTreeSet<String>) -> Vec<usize> {
        let (mut found, mut seen, mut next) = (Vec::new(), BTreeSet::new(), vec![name]);
        while let Some(name) = next.pop() {
            if !seen.insert(name) {
                continue;
            }
            found.extend(self.named.get(name).into_iter().flatten());
            for (file, original, path) in self.exports.get(name).into_iter().flatten() {
                lines.insert(format!("{file}: pub use {path}\n"));
                next.push(original);
            }
        }
        if !found.is_empty() {
            for (file, _, path) in self.exports.get("*").into_iter().flatten() {
                lines.insert(format!("{file}: pub use {path}\n"));
            }
        }
        found
    }

    fn define(&mut self, file: &str, name: &Ident, text: String, names: Names, anywhere: bool) {
        let of_name = self.named.entry(name.to_string()).or_default();
        of_name.push(self.all.len());
        self.all.push(Definition {
            file: file.to_owned(),
            text,
            anywhere,
            names,
        });
    }

    fn item(&mut self, file: &str, item: &Item, conditional: bool) {
        let mut names = Names::default();
        let conditional = |names: &mut Names, attributes: &[Attribute]| {
            if conditional || attributes.iter().any(is_condition) {
                names.stop("a `cfg`");
            }
        };
        match item {
            Item::Struct(item) => {
                let mut item = item.clone();
                conditional(&mut names, &item.attrs);
                names.generics(&item.generics);
                item.vis = Visibility::Inherited;
                names.stored_type(&mut item.attrs);
                names.fields(&mut item.fields);
                let text = item.to_token_stream().to_string();
                self.define(file, &item.ident, text, names, false);
            }
            Item::Enum(item) => {
                let mut item = item.clone();
                conditional(&mut names, &item.attrs);
                names.generics(&item.generics);
                item.vis = Visibility::Inherited;
                names.stored_type(&mut item.attrs);
                for variant in &mut item.variants {
                    names.serde(&mut variant.attrs);
                    names.fields(&mut variant.fields);
                }
                let text = item.to_token_stream().to_string();
                self.define(file, &item.ident, text, names, false);
            }
            Item::Type(item) => {
                conditional(&mut names, &item.attrs);
                names.generics(&item.generics);
                names.visit_type(&item.ty);
                let (name, generics, ty) = (&item.ident, &item.generics, &item.ty);
                let text = quote!(type #name #generics = #ty;).to_string();
                self.define(file, name, text, names, false);
            }
            Item::Const(item) if item.ident != "_" && !test_only(&item.attrs) => {
                conditional(&mut names, &item.attrs);
                names.visit_type(&item.ty);
                names.visit_expr(&item.expr);
                let (name, ty, value) = (&item.ident, &item.ty, &item.expr);
                let text = quote!(const #name: #ty = #value;).to_string();
                self.define(file, name, text, names, false);
            }
            Item::Fn(item) if !test_only(&item.attrs) => {
                conditional(&mut names, &item.attrs);
                names.visit_item_fn(item);
                let (signature, block) = (&item.sig, &item.block);
                let text = quote!(#signature #block).to_string();
                self.define(file, &item.sig.ident, text, names, false);
            }
            Item::Trait(item) => {
                conditional(&mut names, &item.attrs);
                names.visit_item_trait(item);
                let text = item.to_token_stream().to_string();
                self.define(file, &item.ident, text, names, false);
            }
            // An implementation of a known trait belongs to its type, and one
            // of the crate's own traits to that trait.
            Item::Impl(item) => {
                let Some((path, _)) = &item.trait_ else {
                    return;
                };
                let Some(name) = path.segments.last() else {
                    return;
                };
                let mut of = &name.ident;
                if of == "Error" {
                    return;
                }
                if KNOWN.contains(&of.to_string().as_str()) {
                    let syn::Type::Path(ty) = &*item.self_ty else {
                        return;
                    };
                    let Some(last) = ty.path.segments.last() else {
                        return;
                    };
                    of = &last.ident;
                }
                conditional(&mut names, &item.attrs);
                names.visit_item_impl(item);
                let text = item.to_token_stream().to_string();
                self.define(file, of, text, names, true);
            }
            Item::Mod(item) if !test_only(&item.attrs) => {
                let condition = item.attrs.iter().any(is_condition);
                let Some((_, items)) = &item.content else {
                    if condition {
                        let (folder, _) = file.rsplit_once('/').unwrap_or(("", file));
                        let own = file.trim_end_matches(".rs");
                        for folder in [folder, own] {
                            self.conditional.insert(format!("{folder}/{}", item.ident));
                        }
                    }
                    return;
                };
                conditional(&mut names, &item.attrs);
                for inner in items {
                    self.item(file, inner, condition);
                }
                names.visit_item_mod(item);
                let name = &item.ident;
                let text = quote!(mod #name { #(#items)* }).to_string();
                self.define(file, name, text, names, false);
            }
            Item::Use(item) => {
                let condition = item.attrs.iter().any(is_condition);
                let start = if condition { "cfg " } else { "" };
                let public = !matches!(item.vis, Visibility::Inherited);
                self.imports(file, public, start.to_owned(), &item.tree);
            }
            // A macro can define anything. Its rules alone define nothing.
            Item::Macro(item) if item.ident.is_none() && !test_only(&item.attrs) => {
                self.conditional
                    .insert(file.trim_end_matches(".rs").to_owned());
            }
            _ => {}
        }
    }

    fn imports(&mut self, file: &str, public: bool, path: String, tree: &UseTree) {
        let (name, original) = match tree {
            UseTree::Path(tree) => {
                return self.imports(file, public, format!("{path}{}::", tree.ident), &tree.tree);
            }
            UseTree::Group(group) => {
                for tree in &group.items {
                    self.imports(file, public, path.clone(), tree);
                }
                return;
            }
            UseTree::Name(tree) => (tree.ident.to_string(), tree.ident.to_string()),
            UseTree::Rename(tree) => (tree.rename.to_string(), tree.ident.to_string()),
            UseTree::Glob(_) => ("*".to_owned(), "*".to_owned()),
        };
        let path = format!("{path}{original} as {name}");
        if public {
            let exports = self.exports.entry(name.clone()).or_default();
            exports.push((file.to_owned(), original.clone(), path.clone()));
        }
        let imports = self.imports.entry((file.to_owned(), name)).or_default();
        imports.push((original, path));
    }
}

impl Names {
    fn stop(&mut self, problem: &str) {
        self.problem
            .get_or_insert_with(|| format!("{problem} can't be followed"));
    }

    fn generics(&mut self, generics: &syn::Generics) {
        for parameter in &generics.params {
            match parameter {
                syn::GenericParam::Type(ty) => self.own.insert(ty.ident.to_string()),
                syn::GenericParam::Const(value) => self.own.insert(value.ident.to_string()),
                syn::GenericParam::Lifetime(_) => continue,
            };
        }
    }

    /// Take a type's own attributes. Only Serde can store it by itself.
    fn stored_type(&mut self, attributes: &mut Vec<Attribute>) {
        let mut derived = false;
        for attribute in attributes.iter().filter(|a| a.path().is_ident("derive")) {
            let _ = attribute.parse_nested_meta(|meta| {
                derived |=
                    meta.path.segments.last().is_some_and(|last| {
                        last.ident == "Serialize" || last.ident == "Deserialize"
                    });
                Ok(())
            });
        }
        if derived {
            self.serde(attributes);
        } else {
            attributes.clear();
        }
    }

    /// Keep only Serde's attributes and take the names in them. Returns
    /// whether the field they belong to is skipped.
    fn serde(&mut self, attributes: &mut Vec<Attribute>) -> bool {
        let mut skipped = false;
        let conditional = attributes.iter().any(is_condition);
        attributes.retain(|attribute| attribute.path().is_ident("serde"));
        for attribute in attributes.iter() {
            let list = attribute
                .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated);
            let Ok(list) = list else {
                self.other_serde(attribute);
                continue;
            };
            for meta in &list {
                let key = meta.path().to_token_stream().to_string();
                let path = match meta {
                    syn::Meta::NameValue(syn::MetaNameValue {
                        value:
                            syn::Expr::Lit(syn::ExprLit {
                                lit: syn::Lit::Str(value),
                                ..
                            }),
                        ..
                    }) => value.parse::<syn::Path>().ok(),
                    _ => None,
                };
                match (&*key, path) {
                    ("skip", _) => skipped = true,
                    // `default` alone only matters for a skipped field.
                    ("bound" | "transparent" | "default", _) => {}
                    ("with" | "remote", Some(path)) => {
                        let last = path.segments.last().expect("a path has a segment");
                        self.needed.insert((last.ident.to_string(), true));
                    }
                    ("deserialize_with" | "serialize_with", Some(path)) => {
                        // The function's module, or a function by itself
                        let mut names = path.segments.iter().rev();
                        let function = names.next().expect("a path has a segment");
                        let module = names.next().unwrap_or(function);
                        self.needed.insert((module.ident.to_string(), true));
                    }
                    _ => self.other_serde(attribute),
                }
            }
        }
        if conditional && !skipped {
            self.stop("a `cfg`");
        }
        skipped
    }

    fn other_serde(&mut self, attribute: &Attribute) {
        self.stop(&format!("`{}`", attribute.to_token_stream()));
    }

    /// Keep the serialized fields and take the names in them.
    fn fields(&mut self, fields: &mut Fields) {
        let list: &mut Punctuated<Field, _> = match fields {
            Fields::Named(fields) => &mut fields.named,
            Fields::Unnamed(fields) => &mut fields.unnamed,
            Fields::Unit => return,
        };
        for mut field in std::mem::take(list) {
            if self.serde(&mut field.attrs) {
                continue;
            }
            field.vis = Visibility::Inherited;
            self.visit_type(&field.ty);
            list.push(field);
        }
    }

    /// Take the names of a path: `Type`, `module::Type` or `Type::name`.
    fn path(&mut self, path: &syn::Path, called: bool) {
        for segment in &path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
        let is_type = |name: &str| name.starts_with(char::is_uppercase) || KNOWN.contains(&name);
        let names: Vec<_> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let first = names.iter().position(|name| is_type(name));
        let last = names.len() - 1;
        let first = first.unwrap_or(last);
        let name = &names[first];
        if name != "Self" {
            if is_type(name) || called || last > 0 {
                self.needed.insert((name.clone(), first > 0));
            } else {
                self.possible.insert(name.clone());
            }
        }
        for name in &names[first + 1..] {
            // A variant is part of its type's text. A constant isn't.
            let variant = name.starts_with(char::is_uppercase)
                && name.contains(|letter: char| letter.is_lowercase());
            if !variant && !CALLS.contains(&name.as_str()) {
                self.stop(&format!("`{}`", names.join("::")));
            }
        }
    }

    fn qualified(&mut self, of: &Option<syn::QSelf>) {
        if let Some(of) = of {
            if of.as_token.is_some() {
                self.stop("`<… as …>`");
            }
            self.visit_type(&of.ty);
        }
    }

    /// After `<T>`, only these names can follow.
    fn follows(&mut self, path: &syn::Path) {
        for segment in &path.segments {
            let name = segment.ident.to_string();
            if !CALLS.contains(&name.as_str()) {
                self.stop(&format!("`<…>::{name}`"));
            }
        }
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.path(path, false);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        self.qualified(&path.qself);
        if path.qself.is_some() {
            self.follows(&path.path);
        } else {
            self.path(&path.path, false);
        }
    }

    fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
        self.qualified(&path.qself);
        if path.qself.is_some() {
            self.follows(&path.path);
        } else {
            self.path(&path.path, false);
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        match &*call.func {
            syn::Expr::Path(function) if function.qself.is_none() => {
                self.path(&function.path, true);
            }
            other => self.visit_expr(other),
        }
        call.args
            .iter()
            .for_each(|argument| self.visit_expr(argument));
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if !CALLS.contains(&name.as_str()) {
            // A function inside the same definition can be the method.
            self.needed.insert((name, false));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_signature(&mut self, signature: &'ast syn::Signature) {
        self.own.insert(signature.ident.to_string());
        visit::visit_signature(self, signature);
    }

    fn visit_generics(&mut self, generics: &'ast syn::Generics) {
        self.generics(generics);
        visit::visit_generics(self, generics);
    }

    fn visit_macro(&mut self, called: &'ast syn::Macro) {
        // Its text is part of the definition, and it stores nothing.
        if !called.path.is_ident("unreachable") {
            self.stop(&format!("the macro `{}`", called.path.to_token_stream()));
        }
    }

    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        if is_condition(attribute) {
            self.stop("a `cfg`");
        }
    }

    fn visit_visibility(&mut self, _: &'ast Visibility) {}

    // Imports are looked up by name, and an inner type has its own entry.
    fn visit_item_use(&mut self, _: &'ast syn::ItemUse) {}

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        self.needed.insert((item.ident.to_string(), false));
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        self.needed.insert((item.ident.to_string(), false));
    }
}

fn is_condition(attribute: &Attribute) -> bool {
    attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr")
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
