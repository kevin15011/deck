#[path = "src/whisper_assets.rs"]
mod whisper_assets;

use std::{path::PathBuf, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output.status.success().then_some(())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn bundle_whisper(output: &std::path::Path) {
    const ENV: &str = "DECK_BUNDLED_WHISPER_DIR";
    println!("cargo:rerun-if-env-changed={ENV}");
    let source = std::env::var_os(ENV).map(PathBuf::from);
    let key = match std::env::var("TARGET").unwrap().as_str() {
        "x86_64-unknown-linux-gnu" => "linux-x64",
        "aarch64-apple-darwin" => "darwin-arm64",
        _ => "",
    };
    let baseline = whisper_assets::engine_asset(key, false);
    let accelerated =
        whisper_assets::engine_asset(key, true).filter(|name| Some(*name) != baseline);
    for name in baseline
        .into_iter()
        .chain(accelerated)
        .chain(["whisper-license"])
    {
        let destination = output.join(name);
        if let Some(source) = &source {
            let asset = source.join(name);
            println!("cargo:rerun-if-changed={}", asset.display());
            if asset.is_file() {
                std::fs::copy(&asset, destination).expect("Cannot embed managed whisper.cpp");
                continue;
            }
        }
        std::fs::write(destination, []).expect("Cannot prepare optional Whisper asset");
    }
}

fn main() {
    for path in [
        "src",
        "assets",
        "../shared",
        "Cargo.toml",
        "../../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let head_ref = git(&["symbolic-ref", "-q", "HEAD"]);
    for path in ["HEAD", "packed-refs"]
        .into_iter()
        .chain(head_ref.as_deref())
    {
        if let Some(path) =
            git(&["rev-parse", "--git-path", path]).filter(|p| std::path::Path::new(p).is_file())
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    if let Some(sha) = git(&["rev-parse", "--verify", "HEAD"]) {
        println!("cargo:rustc-env=DECK_BUILD_GIT_SHA={sha}");
    }
    println!("cargo:rustc-env=DECK_BUILD_ID={}", uuid::Uuid::new_v4());
    println!(
        "cargo:rustc-env=DECK_BUILD_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
    let assets = std::path::Path::new("../../dist/assets");
    println!("cargo:rerun-if-changed=../../dist/assets");
    let bridge = std::path::Path::new("../../dist/claude-sdk.mjs");
    println!("cargo:rerun-if-changed={}", bridge.display());
    let output_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    bundle_whisper(&output_dir);
    let output = output_dir.join("claude-sdk.mjs");
    if bridge.is_file() {
        std::fs::copy(bridge, output).expect("Cannot embed Claude SDK bridge");
    } else {
        // A Cargo-only build can still run Codex and OpenCode.
        std::fs::write(output, []).expect("Cannot prepare optional bridge asset");
    }
    assert!(
        assets.join("app.js").is_file(),
        "Build browser assets first: ./scripts/build.sh (see scripts/env.sh for the local toolchain)"
    );
}
