//! `cargo xtask parity-map [--check]`: writes `design/parity-map.json`, the index of every `parity(id)` probe in the
//! code and the official selector each id has in the layout maps of `tests/parity/*.json`.
//!
//! The selectors themselves cannot come from the code: they are the official class names read from the DOM dumps,
//! kept by hand in `tests/parity/<screen>[-<variant prefix>].json` (what `cargo xtask parity` compares through). This
//! index puts both sides together so a probe without a selector, or a selector without a probe, is visible.
//!
//! Schema: `{ "ids": { "<id>": { "probes": ["app/src/ui.rs:123"], "maps": { "<map>": <selector> } } },
//! "dynamic_probes": ["<file>:<line>"], "maps_without_literal_probe": ["<map>/<id>"] }`, where a selector is
//! `{ "class": prefix, "tag"?, "ancestor"?, "ancestor_id"?, "attribute"?, "value"? }` and a dynamic probe is a call
//! whose id is not a string literal (computed at run time, so only its call site is listed).

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const OUTPUT: &str = "design/parity-map.json";
const METHODS: [&str; 5] = [
    ".parity_with_border(",
    ".parity_left(",
    ".parity_right(",
    ".parity_below(",
    ".parity(",
];

#[derive(Default)]
struct Probes {
    literal: BTreeMap<String, Vec<String>>,
    dynamic: Vec<String>,
}

/// Every probe call in `text`: a literal id with its line, or the line of a call whose id is computed.
fn probes_in(text: &str) -> (Vec<(String, usize)>, Vec<usize>) {
    let (mut literal, mut dynamic) = (Vec::new(), Vec::new());
    let line_of = |at: usize| text[..at].matches('\n').count() + 1;
    let mut at = 0;
    while let Some((offset, method)) = METHODS
        .iter()
        .filter_map(|method| text[at..].find(method).map(|offset| (offset, *method)))
        .min_by_key(|(offset, _)| *offset)
    {
        let start = at + offset;
        let after = start + method.len();
        at = after;
        let rest = text[after..].trim_start();
        if let Some(body) = rest.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                literal.push((body[..end].to_owned(), line_of(start)));
            }
        } else if !rest.starts_with(')') {
            dynamic.push(line_of(start));
        }
    }
    (literal, dynamic)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn scan(repo: &Path) -> Result<Probes> {
    let mut files = Vec::new();
    rust_files(&repo.join("app").join("src"), &mut files);
    let mut probes = Probes::default();
    for file in files {
        // The trait's own definition is not a probe.
        if file.ends_with(Path::new("app/src/parity.rs")) {
            continue;
        }
        let text = fs::read_to_string(&file)?;
        let name = file
            .strip_prefix(repo)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let (literal, dynamic) = probes_in(&text);
        for (id, line) in literal {
            probes
                .literal
                .entry(id)
                .or_default()
                .push(format!("{name}:{line}"));
        }
        probes
            .dynamic
            .extend(dynamic.into_iter().map(|line| format!("{name}:{line}")));
    }
    Ok(probes)
}

/// The layout maps by name (`channel`, `friends-tab-add`), each id with its selector.
fn maps(repo: &Path) -> Result<BTreeMap<String, Map<String, Value>>> {
    let dir = repo.join("tests").join("parity");
    let mut out = BTreeMap::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let value: Value = serde_json::from_slice(&fs::read(&path)?)
            .with_context(|| format!("parsing {}", path.display()))?;
        let Value::Object(map) = value else {
            bail!("{} is not an object", path.display());
        };
        out.insert(name, map);
    }
    Ok(out)
}

pub fn generate(repo: &Path) -> Result<String> {
    let probes = scan(repo)?;
    let maps = maps(repo)?;
    let mut ids: BTreeMap<String, (Vec<String>, Map<String, Value>)> = BTreeMap::new();
    for (id, sites) in &probes.literal {
        ids.entry(id.clone()).or_default().0 = sites.clone();
    }
    let mut without = BTreeSet::new();
    for (name, map) in &maps {
        for (id, selector) in map {
            ids.entry(id.clone())
                .or_default()
                .1
                .insert(name.clone(), selector.clone());
            if !probes.literal.contains_key(id) {
                without.insert(format!("{name}/{id}"));
            }
        }
    }
    let ids: Map<String, Value> = ids
        .into_iter()
        .map(|(id, (sites, maps))| (id, json!({ "probes": sites, "maps": maps })))
        .collect();
    let value = json!({
        "ids": ids,
        "dynamic_probes": probes.dynamic,
        "maps_without_literal_probe": without,
    });
    Ok(serde_json::to_string_pretty(&value)? + "\n")
}

/// Writes through a file of this process's own and a rename, so a reader never sees half a file and two runs never
/// interleave.
fn write_atomically(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path).with_context(|| format!("writing {}", path.display()))
}

/// Regenerates the index when it does not exist; true when it did not.
pub fn refresh_if_missing(repo: &Path) -> Result<bool> {
    let path = repo.join(OUTPUT);
    if path.exists() {
        return Ok(false);
    }
    write_atomically(&path, &generate(repo)?)?;
    Ok(true)
}

pub fn run(repo: &Path, args: &[&str]) -> Result<()> {
    let path = repo.join(OUTPUT);
    let text = generate(repo)?;
    match args {
        [] => {
            write_atomically(&path, &text)?;
            let value: Value = serde_json::from_str(&text)?;
            println!(
                "{}: {} ids, {} dynamic probe sites, {} map entries without a literal probe",
                path.display(),
                value["ids"].as_object().map_or(0, Map::len),
                value["dynamic_probes"].as_array().map_or(0, Vec::len),
                value["maps_without_literal_probe"]
                    .as_array()
                    .map_or(0, Vec::len)
            );
            Ok(())
        }
        ["--check"] => {
            let current = fs::read_to_string(&path).unwrap_or_default();
            if current != text {
                bail!(
                    "{} is missing or out of date: run `cargo xtask parity-map`",
                    path.display()
                );
            }
            println!("{} is up to date", path.display());
            Ok(())
        }
        _ => bail!("usage: cargo xtask parity-map [--check]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_computed_ids_are_told_apart() {
        let text = "div()\n    .parity(\"chat\")\n    .parity_with_border(\n        \"modal\", 1.)\n    .parity(id)\n    .parity_below(\"line\", 1.)\nfn parity(self) {}\n";
        let (literal, dynamic) = probes_in(text);
        assert_eq!(
            literal,
            vec![
                ("chat".to_owned(), 2),
                ("modal".to_owned(), 3),
                ("line".to_owned(), 6)
            ]
        );
        assert_eq!(dynamic, vec![5]);
    }
}
