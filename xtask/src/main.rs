mod asar;
mod audit;
mod client;
mod coverage;
mod drift;
mod gaps;
mod headless;
mod layout;
mod legacy_v0_3_0;
mod package;
mod package_linux;
mod parity;
mod parity_map;
mod perf;
mod plugins_off;
mod replay;
mod report;
mod snapshot;
mod zip;

use anyhow::{Result, bail};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    let manifest = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(manifest)
        .parent()
        .expect("xtask lives inside the repository")
        .to_owned()
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["snapshot", "pin", rest @ ..] => snapshot::pin(&repo_root(), rest),
        ["client", rest @ ..] => client::run(&repo_root(), rest),
        ["audit"] => audit::run(&repo_root(), false),
        ["audit", "--update-ledger"] => audit::run(&repo_root(), true),
        ["gaps"] => gaps::run(&repo_root()),
        ["report"] => report::run(&repo_root()),
        ["parity", rest @ ..] => parity::run(&repo_root(), rest),
        ["parity-map", rest @ ..] => parity_map::run(&repo_root(), rest),
        ["drift", rest @ ..] => drift::run(&repo_root(), rest),
        ["package", "--check"] => package::check(&repo_root()),
        ["package", rest @ ..] => package::run_args(&repo_root(), rest),
        ["package-linux", rest @ ..] => package_linux::run_args(&repo_root(), rest),
        ["perf", rest @ ..] => perf::run(&repo_root(), rest),
        ["headless", rest @ ..] => headless::run(&repo_root(), rest),
        ["replay", rest @ ..] => replay::run(rest),
        ["plugins-off", rest @ ..] => plugins_off::run(&repo_root(), rest),
        [] => bail!("usage: cargo xtask <command>"),
        other => bail!("not implemented yet: {}", other.join(" ")),
    }
}
