use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../verso-core/i18n_build.rs"]
mod i18n_build;

fn git_rev_parse(args: &[&str]) -> Option<String> {
    Command::new("git")
        .arg("rev-parse")
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn main() {
    // Linked worktrees have their own HEAD but share branch refs.
    let git_path = |name: &str| git_rev_parse(&["--git-path", name]).map(PathBuf::from);
    let watch = |path: &Path| println!("cargo:rerun-if-changed={}", path.display());
    if let Some(head) = git_path("HEAD") {
        watch(&head);
        if let Ok(contents) = std::fs::read_to_string(head)
            && let Some(reference) = contents.trim().strip_prefix("ref: ")
            && let Some(branch) = git_path(reference)
        {
            // A packed branch gets a loose ref on the next commit.
            if let Some(path) = branch.ancestors().find(|path| path.exists()) {
                watch(path);
            }
            if let Some(packed) = git_path("packed-refs").filter(|path| path.exists()) {
                watch(&packed);
            }
        }
    }

    let commit = git_rev_parse(&["--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=VERSO_GIT_COMMIT={commit}");

    i18n_build::embed_locales();
    embed_release_notes();
}

/// `dist/release-notes/<version>.txt` as `(version, text)` pairs in
/// `$OUT_DIR/release_notes.rs`, for "What's new" (`update/whats_new.rs`).
fn embed_release_notes() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../dist/release-notes");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut notes: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter_map(|p| Some((p.file_name()?.to_str()?.strip_suffix(".txt")?.to_owned(), p.clone())))
                .collect()
        })
        .unwrap_or_default();
    notes.sort();
    let mut out = String::from("&[\n");
    for (version, path) in notes {
        let path = path.canonicalize().expect("a release notes file");
        out.push_str(&format!("    ({version:?}, include_str!({:?})),\n", path.display().to_string()));
    }
    out.push_str("]\n");
    let target = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("release_notes.rs");
    std::fs::write(target, out).expect("writing release_notes.rs");
}
