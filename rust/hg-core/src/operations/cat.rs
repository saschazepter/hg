// list_tracked_files.rs
//
// Copyright 2020 Antoine Cezar <antoine.cezar@octobus.net>
//
// This software may be used and distributed according to the terms of the
// GNU General Public License version 2 or any later version.

use crate::errors::HgError;
use crate::errors::UnsupportedFeatureKind;
use crate::narrow;
use crate::repo::Repo;
use crate::revlog::Node;
use crate::utils::RawData;
use crate::utils::hg_path::HgPath;
use crate::warnings::HgWarningSender;

pub struct CatOutput<'a> {
    /// Whether any file in the manifest matched the paths given as CLI
    /// arguments
    pub found_any: bool,
    /// The contents of matching files, in manifest order
    pub results: Vec<(&'a HgPath, RawData)>,
    /// Which of the CLI arguments did not match any manifest file
    pub missing: Vec<&'a HgPath>,
    /// The node ID that the given revset was resolved to
    pub node: Node,
}

/// Output the given revision of files
///
/// * `root`: Repository root
/// * `rev`: The revision to cat the files from.
/// * `files`: The files to output.
pub fn cat<'a>(
    repo: &Repo,
    revset: &str,
    mut files: Vec<&'a HgPath>,
    warnings: &HgWarningSender,
) -> Result<CatOutput<'a>, HgError> {
    let Some(rev) = crate::revset::resolve_single(revset, repo)?.exclude_wdir()
    else {
        return Err(UnsupportedFeatureKind::WdirCat.into());
    };
    let manifest = repo.manifest_for_rev(rev.into())?;
    let mut results: Vec<(&'a HgPath, RawData)> = vec![];
    let node = *repo.changelog()?.node_from_rev(rev);

    files.sort_unstable();
    files.dedup();

    let narrow_matcher = narrow::matcher(repo, warnings)?;

    let mut missing = vec![];
    for file_path in files.into_iter().filter(|f| narrow_matcher.matches(f)) {
        let Some(entry) = manifest.find_by_path(file_path)? else {
            missing.push(file_path);
            continue;
        };
        let file_log = repo.filelog(file_path)?;
        results.push((
            file_path,
            file_log.data_for_node(entry.node_id()?)?.into_file_data()?,
        ));
    }

    let found_any = !results.is_empty();
    Ok(CatOutput { found_any, results, missing, node })
}
