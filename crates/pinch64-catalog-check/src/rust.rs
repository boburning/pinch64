// SPDX-License-Identifier: GPL-3.0-or-later

//! Syn owns Rust syntax. Recognize only the table expressions we audit.
//! No macro expansion, rustc invocation or execution of supplied Rust.

use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use syn::{Expr, File, Item, ItemConst, Lit};

pub fn parse(source: &str) -> Result<File> {
    syn::parse_file(source).map_err(|err| anyhow::anyhow!("Invalid Rust source: {err}"))
}

pub fn constants(file: &File) -> Result<HashMap<String, &ItemConst>> {
    let mut values = HashMap::new();
    for item in &file.items {
        if let Item::Const(value) = item {
            ensure!(
                values.insert(value.ident.to_string(), value).is_none(),
                "Duplicate constant {}",
                value.ident
            );
        }
    }
    Ok(values)
}

pub fn number(expr: &Expr) -> Result<usize> {
    if let Expr::Lit(v) = expr
        && let Lit::Int(int) = &v.lit
    {
        return int
            .base10_parse()
            .map_err(|_| anyhow::anyhow!("Invalid unsigned integer"));
    }
    bail!("Expected a literal integer")
}

pub fn resolve<'a>(
    mut expr: &'a Expr,
    values: &HashMap<String, &'a ItemConst>,
) -> Result<&'a Expr> {
    let mut seen = HashSet::new();
    loop {
        match expr {
            Expr::Reference(value) => expr = &value.expr,
            Expr::Path(path) if path.path.get_ident().is_some() => {
                let name = path.path.get_ident().unwrap().to_string();
                ensure!(seen.insert(name.clone()), "Recursive constant {name}");
                expr = &values
                    .get(&name)
                    .with_context(|| format!("unknown name {name}"))?
                    .expr;
            }
            _ => return Ok(expr),
        }
    }
}

pub fn array(expr: &Expr, length: usize) -> Result<Vec<&Expr>> {
    match expr {
        Expr::Array(items) if items.elems.len() == length => Ok(items.elems.iter().collect()),
        Expr::Repeat(item) if number(&item.len)? == length => Ok(vec![&item.expr; length]),
        _ => bail!("Expected {length} array elements"),
    }
}

pub fn pair(expr: &Expr) -> Result<(&Expr, &Expr)> {
    if let Expr::Tuple(pair) = expr
        && pair.elems.len() == 2
    {
        return Ok((&pair.elems[0], &pair.elems[1]));
    }
    bail!("Expected pair")
}
