// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Reason, require};
use crate::PACKAGE;
use anyhow::{Context, Result};
use regex::Regex;
use roxmltree::{Document, Node};
use std::sync::LazyLock;

pub type Bounds = [u32; 4];
type Nodes<'a> = Vec<Node<'a, 'a>>;

fn bounds(node: Node<'_, '_>) -> Result<Bounds> {
    static BOUNDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\[(\d+),(\d+)\]\[(\d+),(\d+)\]$").unwrap());
    let raw = node
        .attribute("bounds")
        .context(Reason("missing UI bounds"))?;
    let fields = BOUNDS.captures(raw).context(Reason("invalid UI bounds"))?;
    let coords = [
        fields[1].parse()?,
        fields[2].parse()?,
        fields[3].parse()?,
        fields[4].parse()?,
    ];
    let [x, y, right, bottom] = coords;
    require(right > x && bottom > y, "empty UI bounds")?;
    Ok(coords)
}

pub fn tree(data: &[u8]) -> Result<Document<'_>> {
    let dump = std::str::from_utf8(data)?;
    let (_, end) = dump
        .split_once("<hierarchy")
        .context(Reason("UI unavailable"))?;
    let start = dump.len() - end.len() - "<hierarchy".len();
    let end = end.find("</hierarchy>").context(Reason("UI unavailable"))?
        + start
        + "<hierarchy".len()
        + "</hierarchy>".len();
    let tree = Document::parse(&dump[start..end])?;
    require(
        tree.root_element().has_tag_name("hierarchy"),
        "UI unavailable",
    )?;
    Ok(tree)
}

fn nodes<'a>(tree: &'a Document<'_>, packages: &[&str]) -> Nodes<'a> {
    tree.descendants()
        .filter(|n| {
            n.has_tag_name("node")
                && n.attribute("package")
                    .is_some_and(|p| packages.contains(&p))
        })
        .collect()
}

/// Match only one enabled node, distinguishing drawer or file titles from
/// toolbars and breadcrumbs. The caller must confirm focus just before tap.
pub fn target<'a>(
    tree: &'a Document<'_>,
    packages: &[&str],
    label: &str,
    title: bool,
) -> Result<(&'a str, u32, u32)> {
    let mut found = nodes(tree, packages).into_iter().filter(|n| {
        n.attribute("enabled") == Some("true")
            && (!title || n.attribute("resource-id") == Some("android:id/title"))
            && (n.attribute("text") == Some(label) || n.attribute("content-desc") == Some(label))
    });
    let node = found.next().context(Reason("unexpected picker or UI"))?;
    require(found.next().is_none(), "ambiguous picker or UI")?;
    let [x, y, right, bottom] = bounds(node)?;
    Ok((
        node.attribute("package").unwrap(),
        x.midpoint(right),
        y.midpoint(bottom),
    ))
}

#[derive(Debug, PartialEq)]
pub enum Screen {
    Failed(&'static str),
    Running(Bounds),
}

pub fn screen(tree: &Document<'_>) -> Result<Screen> {
    let matched = nodes(tree, &[PACKAGE]);
    let mut running = false;
    let mut surface = None;
    for node in matched {
        let text = node.attribute("text").unwrap_or("");
        if text.starts_with("The guest stopped:") {
            return Ok(Screen::Failed("guest stopped"));
        }
        if text.starts_with("The scanout is outside the diagnostic subset") {
            return Ok(Screen::Failed("scanout rejected"));
        }
        running |= text == "Running";
        if node.attribute("class") == Some("android.view.SurfaceView") {
            require(surface.is_none(), "ambiguous app surface")?;
            surface = Some(bounds(node)?);
        }
    }
    require(running, "no running diagnostic")?;
    Ok(Screen::Running(
        surface.context(Reason("missing app surface"))?,
    ))
}

pub fn loader(log: &str) -> Result<(&str, &str)> {
    static LOAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)Load [^\n]*!/lib/([A-Za-z0-9_-]+)/libpinch64_android\.so .*: ok\r?$")
            .unwrap()
    });
    let row = LOAD
        .captures(log)
        .context(Reason("native load unconfirmed"))?;
    Ok((row.get(0).unwrap().as_str(), row.get(1).unwrap().as_str()))
}
