// SPDX-License-Identifier: GPL-3.0-or-later

//! The ordinary compiler owns individual word effects. Use those exact
//! items in the private build, without adding research features to the
//! core or making the ordinary compiler depend on a cartridge context.

use quote::quote;
use std::fs;
use std::path::PathBuf;
use syn::{ImplItem, Item};

fn source(path: &str) -> String {
    let path = format!("../../crates/{path}");
    println!("cargo:rerun-if-changed={path}");
    fs::read_to_string(path).unwrap()
}

fn items(path: &str) -> impl Iterator<Item = Item> {
    syn::parse_file(&source(path)).unwrap().items.into_iter()
}

// The region has its own scalar register file, block exits and calls.
// Keep the ordinary types and lowerings, including DMEM wraparound.
fn operation(mut item: Item) -> Option<Item> {
    match &mut item {
        Item::Enum(e) if e.ident == "Operation" => {
            // The ordinary emitter matches these variants. Regions reject
            // ordinary host calls, have a separate vector helper ABI and
            // leave through their own exits.
            for name in ["Call", "SaveBase", "CallPair", "Boundary", "Mark"] {
                let variant = e.variants.iter_mut().find(|v| v.ident == name).unwrap();
                variant.attrs.push(
                    syn::parse_quote!(#[expect(dead_code, reason = "no ordinary host in a region")]),
                );
            }
        }
        Item::Enum(e) if ["Mark", "Slice", "Lane"].iter().any(|name| e.ident == name) => {
            e.attrs.push(
                syn::parse_quote!(#[expect(dead_code, reason = "no camera marks in a region")]),
            );
        }
        Item::Const(_) | Item::Enum(_) => {}
        Item::Struct(s)
            if matches!(
                s.ident.to_string().as_str(),
                "Transfer" | "VectorByte" | "Frame"
            ) => {}
        Item::Fn(f) if f.sig.ident == "big_endian" => {}
        Item::Impl(i) => {
            let syn::Type::Path(ty) = &*i.self_ty else {
                return None;
            };
            match ty.path.segments.last()?.ident.to_string().as_str() {
                "Width" | "TransferKind" | "Transfer" | "VectorByte" => {}
                "Emitter" => i.items.retain(|method| {
                    let ImplItem::Fn(f) = method else {
                        return false;
                    };
                    !["register", "write", "leave"]
                        .iter()
                        .any(|name| f.sig.ident == name)
                }),
                _ => return None,
            }
        }
        _ => return None,
    }
    Some(item)
}

pub fn prepare() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // Same host ISA selection, publication errors and allocation lifetime.
    let jit = items("pinch64-native/src/lib.rs").filter(|item| !matches!(item, Item::Mod(_)));
    fs::write(out.join("jit.rs"), quote!(#(#jit)*).to_string()).unwrap();

    let operations = items("pinch64-native/src/rsp.rs").filter_map(operation);
    fs::write(
        out.join("operations.rs"),
        quote!(#[expect(dead_code, reason = "regions leave the divider to C")] mod vectors; #(#operations)*).to_string(),
    )
    .unwrap();
    fs::create_dir_all(out.join("vectors")).unwrap();
    for name in ["vectors.rs", "vectors/clip.rs"] {
        fs::write(
            out.join(name),
            source(&format!("pinch64-native/src/rsp/{name}")),
        )
        .unwrap();
    }

    // Only decoding. The pipeline, preparation and scheduling stay out.
    let decoder = items("pinch64-core/src/rsp/blocks.rs")
        .chain(items("pinch64-core/src/rsp_pipeline.rs"))
        .filter(|item| match item {
            Item::Enum(e) => e.ident == "Word" || e.ident == "Exit",
            Item::Fn(f) => matches!(
                f.sig.ident.to_string().as_str(),
                "arithmetic"
                    | "transfer"
                    | "scalar_move"
                    | "interpreted"
                    | "sequential"
                    | "decode"
                    | "vector_compute"
            ),
            _ => false,
        });
    fs::write(out.join("decoder.rs"), quote!(#(#decoder)*).to_string()).unwrap();
}
