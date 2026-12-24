use std::borrow::Cow;

use crate::NULL_REVISION;
use crate::Revision;
use crate::dirstate::status::StatusPath;
use crate::errors::HgError;
use crate::matchers::Matcher;
use crate::repo::Repo;
use crate::revlog::RevlogError;
use crate::revlog::manifest::DecodedManifestEntry;
use crate::revlog::manifest::Manifest;
use crate::revlog::manifest_diff::ManifestDiffItem;
use crate::utils::filter_map_results;
use crate::utils::hg_path::HgPath;
use crate::utils::hg_path::HgPathBuf;

#[derive(Debug, Copy, Clone)]
pub enum DiffStatus {
    Removed,
    Added,
    Matching,
    Modified,
}

/// What copy/rename information to report.
pub enum ListCopies {
    /// Report copies only for added files.
    Added,
    /// Report copies for files that are added or modified.
    AddedOrModified,
}

/// Strategy for determining a file's copy source.
enum CopyStrategy<'a> {
    /// Use the [`Repo`] to look up copy information in filelog metadata.
    /// Assumes we are producing the status for a single changeset.
    Change(&'a Repo),
    // TODO: For --rev --rev --copies use a precomputed copy map
}

pub struct StatusRevRev<'a, M> {
    manifest1: Manifest,
    manifest2: Manifest,
    narrow_matcher: M,
    copies: Option<(ListCopies, CopyStrategy<'a>)>,
    /// Whether to also return the files that did not change.
    clean: bool,
}

pub fn status_rev_rev_no_copies<M: Matcher>(
    repo: &Repo,
    rev1: Revision,
    rev2: Revision,
    narrow_matcher: M,
    clean: bool,
) -> Result<StatusRevRev<'_, M>, HgError> {
    Ok(StatusRevRev {
        manifest1: repo.manifest_for_rev(rev1.into())?,
        manifest2: repo.manifest_for_rev(rev2.into())?,
        narrow_matcher,
        copies: None,
        clean,
    })
}

/// Computes the status of `rev` against its first parent.
pub fn status_change<M: Matcher>(
    repo: &Repo,
    rev: Revision,
    narrow_matcher: M,
    list_copies: Option<ListCopies>,
    clean: bool,
) -> Result<StatusRevRev<'_, M>, HgError> {
    let parent = repo.changelog()?.revlog.get_entry(rev)?.p1();
    let parent = parent.unwrap_or(NULL_REVISION);
    Ok(StatusRevRev {
        manifest1: repo.manifest_for_rev(parent.into())?,
        manifest2: repo.manifest_for_rev(rev.into())?,
        narrow_matcher,
        copies: list_copies.map(|list| (list, CopyStrategy::Change(repo))),
        clean,
    })
}

impl<M: Matcher> StatusRevRev<'_, M> {
    /// Iterates over the files that the narrow matcher matches, with their
    /// status.
    pub fn iter(
        &self,
    ) -> impl Iterator<Item = Result<(StatusPath<'_>, DiffStatus), RevlogError>>
    {
        let diff = self.manifest1.diff(&self.manifest2, self.clean);
        filter_map_results(diff, |item| {
            let (path, status, new_entry) = match item {
                ManifestDiffItem::Removed(entry) => {
                    (entry.path, DiffStatus::Removed, None)
                }
                ManifestDiffItem::Added(entry) => {
                    (entry.path, DiffStatus::Added, Some(entry))
                }
                ManifestDiffItem::Changed(_, entry) => {
                    (entry.path, DiffStatus::Modified, Some(entry))
                }
                ManifestDiffItem::Clean(path) => {
                    (path, DiffStatus::Matching, None)
                }
            };
            if !self.narrow_matcher.matches(path) {
                return Ok(None);
            }
            let path = StatusPath {
                path: Cow::Borrowed(path),
                copy_source: self
                    .find_copy_source(path, status, new_entry)?
                    .map(Cow::Owned),
            };
            Ok(Some((path, status)))
        })
    }

    /// Returns the path that a file was copied from, if it should be reported.
    fn find_copy_source(
        &self,
        path: &HgPath,
        status: DiffStatus,
        new_entry: Option<DecodedManifestEntry>,
    ) -> Result<Option<HgPathBuf>, RevlogError> {
        let Some(new_entry) = new_entry else {
            return Ok(None);
        };
        let Some((list, strategy)) = &self.copies else {
            return Ok(None);
        };
        match (list, status) {
            (ListCopies::Added, DiffStatus::Added) => {}
            (
                ListCopies::AddedOrModified,
                DiffStatus::Added | DiffStatus::Modified,
            ) => {}
            _ => return Ok(None),
        }
        match strategy {
            CopyStrategy::Change(repo) => {
                let data = repo.filelog(path)?.data_for_node(new_entry.node)?;
                if let Some(copy) = data.metadata()?.parse()?.copy
                    && self.manifest1.find_by_path(copy)?.is_some()
                {
                    return Ok(Some(copy.to_owned()));
                }
            }
        }
        Ok(None)
    }
}
