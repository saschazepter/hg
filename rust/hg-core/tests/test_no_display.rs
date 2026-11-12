//! This file restricts which `hg-core` types can implement `Display`.
//! The purpose is to prevent `Display` on error types. Error presentation
//! should be done explicitly via [`hg::error_display`].

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use regex::Regex;

/// The types of `hg-core` that implement `Display`, as `<file>: <type>`,
/// where `<file>` is relative to `src/`. Do not add error types to this list.
const IMPLEMENTS_DISPLAY: &[&str] = &[
    "dirstate/status.rs: BadType",
    "errors.rs: HgBacktrace",
    "matchers.rs: IncludeMatcher<'_>",
    "narrow/shape.rs: Fingerprint",
    "narrow/shape.rs: ShardName",
    "revlog/mod.rs: Revision",
    "revlog/mod.rs: RevlogType",
    "revlog/mod.rs: UncheckedRevision",
    "sparse.rs: SparseConfigContext",
    "utils/hg_path.rs: HgPath",
    "utils/hg_path.rs: HgPathBuf",
    "utils/strings.rs: JoinDisplay<I, S>",
];

/// Collects the Rust files under `dir`, recursively.
fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("the source directory is readable") {
        let path = entry.expect("the source directory is readable").path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn only_listed_types_implement_display() {
    let implementation = Regex::new(
        r"(?x)
        \bimpl\b (?:\s*<[^{;]*?>)?          # `impl<...>`
        \s+ (?:[\w:]+::)? Display \s+ for   # `path::to::Display for`
        \s+ ([^{]+?)                        # the type
        \s* (?:where\b[^{]*)? \{            # `where ... {`
        ",
    )
    .expect("the pattern is valid");
    let derive = Regex::new(
        r"(?x)
        (                                   # attributes and comments,
            (?:                             # with one level of brackets
                (?: \#\[ (?:[^\[\]] | \[[^\[\]]*\])* \] | //[^\n]* )
                \s*
            )+
        )
        (?:pub(?:\([\w\ ]+\))?\s+)?         # visibility
        (?:struct|enum|union) \s+ (\w+)     # the item
        ",
    )
    .expect("the pattern is valid");
    let derived_trait = Regex::new(r"derive\([^)]*\b(?:Display|Error)\b")
        .expect("the pattern is valid");

    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    rust_files(&source, &mut files);
    let mut found = BTreeSet::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("the source is UTF-8");
        let name = file
            .strip_prefix(&source)
            .expect("the file is in the source directory")
            .display()
            .to_string();
        for captures in implementation.captures_iter(&text) {
            let target = captures[1].split_whitespace().collect::<Vec<_>>();
            found.insert(format!("{name}: {}", target.join(" ")));
        }
        for captures in derive.captures_iter(&text) {
            if derived_trait.is_match(&captures[1]) {
                found.insert(format!("{name}: {}", &captures[2]));
            }
        }
    }

    let listed: BTreeSet<String> =
        IMPLEMENTS_DISPLAY.iter().map(|entry| entry.to_string()).collect();
    let unexpected: Vec<_> = found.difference(&listed).collect();
    assert!(
        unexpected.is_empty(),
        "the errors of `hg-core` must not implement `Display` (see \
        `hg::error_display`); if these types are not errors, add them to \
        `IMPLEMENTS_DISPLAY`: {unexpected:#?}"
    );
    let stale: Vec<_> = listed.difference(&found).collect();
    assert!(
        stale.is_empty(),
        "these types no longer implement `Display`, remove them from \
        `IMPLEMENTS_DISPLAY`: {stale:#?}"
    );
}
