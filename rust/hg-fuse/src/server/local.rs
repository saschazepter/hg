//! Implementation of a [`StoreBackend`] based off a local repository.

use std::convert::Infallible;
use std::sync::atomic::AtomicU32;

use dashmap::DashMap;
use hg::Node;
use hg::errors::HgError;
use hg::matchers::Matcher;
use hg::narrow;
use hg::repo::Repo;
use hg::revlog::manifest::DecodedManifestEntry;
use hg::revlog::manifest::Manifest;
use hg::revlog::manifest_diff::ManifestDiffItem;
use hg::sparse;
use hg::utils::RawData;
use hg::utils::hg_path::HgPath;
use hg::utils::u_u64;
use hg::warnings::HgWarningContext;
use rayon::iter::IntoParallelRefIterator;
use rayon::iter::ParallelIterator;
use self_cell::self_cell;

use crate::server::Config;
use crate::server::store::BackendMode;
use crate::server::store::ChangesetFiles;
use crate::server::store::ChangesetFilesDiff;
use crate::server::store::Error;
use crate::server::store::ErrorKind;
use crate::server::store::FileChangeInfo;
use crate::server::store::FileInfo;
use crate::server::store::FileToken;
use crate::server::store::RevisionIdx;
use crate::server::store::StoreBackend;
use crate::server::store::StoreInfo;

/// A [`StoreBackend`] implementation that uses a normal, local repository.
pub struct LocalBackend {
    /// The backing repository
    repo: Repo,
    /// The configuration applicable to this backend
    server_config: Config,
    /// A cache of file nodeids to their size
    file_nodeid_to_size: DashMap<Node, u64>,
    /// Mapping from revision to revision index
    node_to_idx: DashMap<Node, u32>,
    /// Mapping from revision index to revision
    idx_to_node: DashMap<u32, Node>,
    /// Counter for generating indices for node_to_idx and idx_to_node
    current_idx: AtomicU32,
    /// The narrow matcher for this repository, computed at the start
    narrow_matcher: Box<dyn Matcher + Send + 'static>,
}

impl LocalBackend {
    pub fn new(repo: Repo, backend_mode: BackendMode) -> Result<Self, HgError> {
        let repo_config = repo.config();
        let server_config = Config {
            preload_structure: repo_config
                .get_bool(b"fuse", b"preload-working-copy-structure")?,
            backend_mode,
        };
        let file_nodeid_to_size = DashMap::new();

        let warnings = HgWarningContext::new();
        let narrow_matcher = narrow::matcher(&repo, warnings.sender())?;
        let _ = warnings.finish(|warning| -> Result<(), Infallible> {
            // TODO better warnings
            tracing::warn!("narrow warning: {:?}", warning);
            Ok(())
        });

        Ok(Self {
            repo,
            server_config,
            file_nodeid_to_size,
            node_to_idx: DashMap::new(),
            idx_to_node: DashMap::new(),
            current_idx: AtomicU32::new(1),
            narrow_matcher,
        })
    }

    /// Returns an iterator over this manifest given this sparse matcher
    fn changeset_files_iterator<'manifest>(
        &self,
        manifest: &'manifest Manifest,
        sparse_matcher: &impl Matcher,
    ) -> Result<ChangesetFilesIterator<'manifest>, HgError> {
        let cached_file_sizes = self.file_nodeid_to_size.len();

        // Collect all file sizes in parallel
        let size_span = tracing::debug_span!("computing sizes").entered();
        let vec = manifest
            .par_iter_matching(|path| {
                self.narrow_matcher.matches(path)
                    && sparse_matcher.matches(path)
            })
            .map(|res| {
                let DecodedManifestEntry { path, node: file_node, flags } =
                    res?;
                if let Some(size) = self.file_nodeid_to_size.get(&file_node) {
                    // We already know this size
                    return Ok(FileInfo {
                        path,
                        size: *size,
                        flags,
                        token: LocalToken(file_node),
                    });
                }
                let filelog = self.repo.filelog(path)?;
                // TODO keep a persistent NodeTree of filenode_id -> size until
                // we have it in revlogv2?
                let size = u_u64(filelog.contents_size_for_node(file_node)?);
                self.file_nodeid_to_size.insert(file_node, size);
                Ok(FileInfo { path, size, flags, token: LocalToken(file_node) })
            })
            .collect::<Result<Vec<_>, hg::revlog::RevlogError>>()?;
        drop(size_span);

        let cache_misses = self.file_nodeid_to_size.len() - cached_file_sizes;
        tracing::debug!("cached {} new filelog node sizes", cache_misses);

        Ok(ChangesetFilesIterator { inner: vec })
    }

    /// Returns an iterator over the diff between these manifests, given this
    /// sparse matcher
    fn changeset_files_diff_iterator<'manifests>(
        &self,
        manifest_from: &'manifests Manifest,
        manifest_to: &'manifests Manifest,
        sparse_matcher: &impl Matcher,
    ) -> Result<ChangesetFilesDiffIterator<'manifests>, HgError> {
        let diff = manifest_from
            .diff(manifest_to, false)
            .collect::<Result<Vec<_>, _>>()
            .map_err(HgError::from)?;
        let cached_file_sizes = self.file_nodeid_to_size.len();

        // Collect all file sizes in parallel and generate the diff iterator
        let size_span = tracing::debug_span!("computing sizes").entered();
        let vec = diff
            .par_iter()
            .map(|item| {
                let changed = matches!(item, ManifestDiffItem::Changed(..));
                match item {
                    ManifestDiffItem::Clean(_) => {
                        unreachable!("we did not ask for clean files")
                    }
                    ManifestDiffItem::Added(new)
                    | ManifestDiffItem::Changed(_, new) => {
                        let path = new.path;
                        if !sparse_matcher.matches(path) {
                            return Ok(FileChangeInfo::Removed(path));
                        }
                        if !self.narrow_matcher.matches(path) {
                            return Ok(FileChangeInfo::Removed(path));
                        }
                        let file_node = new.node;
                        let flags = new.flags;
                        if let Some(size) =
                            self.file_nodeid_to_size.get(&file_node)
                        {
                            // We already know this size
                            let file_info = FileInfo {
                                path,
                                size: *size,
                                flags,
                                token: LocalToken(file_node),
                            };
                            if changed {
                                return Ok(FileChangeInfo::Changed(file_info));
                            } else {
                                return Ok(FileChangeInfo::New(file_info));
                            }
                        }
                        let filelog = self.repo.filelog(path)?;
                        // TODO keep a persistent NodeTree of filenode_id ->
                        // size until we have it in
                        // revlogv2?
                        let size =
                            u_u64(filelog.contents_size_for_node(file_node)?);
                        self.file_nodeid_to_size.insert(file_node, size);
                        let file_info = FileInfo {
                            path,
                            size,
                            flags,
                            token: LocalToken(file_node),
                        };
                        if changed {
                            Ok(FileChangeInfo::Changed(file_info))
                        } else {
                            Ok(FileChangeInfo::New(file_info))
                        }
                    }
                    ManifestDiffItem::Removed(old) => {
                        Ok(FileChangeInfo::Removed(old.path))
                    }
                }
            })
            .collect::<Result<Vec<_>, hg::revlog::RevlogError>>()?;
        drop(size_span);

        let cache_misses = self.file_nodeid_to_size.len() - cached_file_sizes;
        tracing::debug!("cached {} new filelog node sizes", cache_misses);

        Ok(ChangesetFilesDiffIterator { inner: vec })
    }
}

impl StoreBackend<LocalToken> for LocalBackend {
    fn server_config(&self) -> &Config {
        &self.server_config
    }

    fn branch(&self, changeset: Node) -> Result<String, Error<LocalToken>> {
        if self.repo.changelog()?.branch(changeset).is_err() {
            // TODO report errors somehow?
            _ = self.repo.reload_revlogs();
        }

        match self.repo.changelog()?.branch(changeset) {
            Ok(branch) => Ok(branch),
            Err(err) => match err {
                HgError::Revlog(hg::revlog::RevlogError::InvalidRevision {
                    ..
                }) => Err(ErrorKind::NoSuchChangeset(changeset))?,
                _ => Err(err)?,
            },
        }
    }

    fn idx_for_node(
        &self,
        changeset: Node,
    ) -> Result<RevisionIdx, Error<LocalToken>> {
        let entry = self.node_to_idx.entry(changeset);
        let idx = match entry {
            dashmap::Entry::Occupied(entry) => *entry.get(),
            dashmap::Entry::Vacant(vacant) => {
                let idx = self
                    .current_idx
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert!(idx < u32::MAX, "inode overflow");
                self.idx_to_node.insert(idx, changeset);
                vacant.insert(idx);
                idx
            }
        };
        Ok(RevisionIdx(idx))
    }

    fn node_for_idx(
        &self,
        idx: RevisionIdx,
    ) -> Result<Node, Error<LocalToken>> {
        Ok(*self
            .idx_to_node
            .get(&idx.0)
            .ok_or(ErrorKind::InvalidRevisionIdx(idx))?)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn changeset_files(
        &self,
        changeset: Node,
    ) -> Result<impl ChangesetFiles<LocalToken>, Error<LocalToken>> {
        if self.repo.changelog()?.rev_from_node(changeset.into()).is_err() {
            // TODO report errors somehow?
            _ = self.repo.reload_revlogs();
        }

        // Get the manifest
        let changeset_rev = self
            .repo
            .changelog()?
            .rev_from_node(changeset.into())
            .map_err(|_| ErrorKind::NoSuchChangeset(changeset))?;
        let manifest = self.repo.manifest_for_node(changeset)?;

        // The sparse matcher
        let warnings = HgWarningContext::new();
        let sparse_matcher = sparse::matcher(
            &self.repo,
            Some(vec![changeset_rev]),
            warnings.sender(),
        )?;
        let _ = warnings.finish(|warning| -> Result<(), Infallible> {
            // TODO better warnings
            tracing::warn!("sparse warning: {:?}", warning);
            Ok(())
        });

        // Create the iterator
        let manifest_files_iterator = ManifestRefIterator::try_new(
            manifest,
            |manifest| -> Result<ChangesetFilesIterator, HgError> {
                self.changeset_files_iterator(manifest, &sparse_matcher)
            },
        )?;
        Ok(manifest_files_iterator)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn changeset_files_diff(
        &self,
        from: Node,
        to: Node,
    ) -> Result<impl ChangesetFilesDiff<LocalToken>, Error<LocalToken>> {
        // Get the manifest
        let changelog = self.repo.changelog()?;
        let changeset_rev_from = changelog
            .rev_from_node(from.into())
            .map_err(|_| ErrorKind::NoSuchChangeset(from))?;
        let manifest_from = self.repo.manifest_for_node(from)?;
        let changeset_rev_to = changelog
            .rev_from_node(to.into())
            .map_err(|_| ErrorKind::NoSuchChangeset(to))?;
        let manifest_to = self.repo.manifest_for_node(to)?;

        // The sparse matcher
        let warnings = HgWarningContext::new();
        let sparse_matcher = sparse::matcher(
            &self.repo,
            Some(vec![changeset_rev_from, changeset_rev_to]),
            warnings.sender(),
        )?;
        let _ = warnings.finish(|warning| -> Result<(), Infallible> {
            // TODO better warnings
            tracing::warn!("sparse warning: {:?}", warning);
            Ok(())
        });

        // Create the iterator
        let manifest_diff_iterator = ManifestRefDiffIterator::try_new(
            (manifest_from, manifest_to),
            |(from, to)| -> Result<ChangesetFilesDiffIterator, HgError> {
                self.changeset_files_diff_iterator(from, to, &sparse_matcher)
            },
        )?;
        Ok(manifest_diff_iterator)
    }

    fn file_data(
        &self,
        changeset: Node,
        path: &HgPath,
        token: LocalToken,
    ) -> Result<RawData, Error<LocalToken>> {
        let Ok(filelog) = self.repo.filelog(path) else {
            return Err(ErrorKind::NoSuchFile {
                changeset,
                path: path.to_owned(),
                token,
            })?;
        };
        let data_for_node = match filelog
            .data_for_node(token.0)
            .and_then(|data| data.into_file_data())
        {
            Ok(data_for_node) => data_for_node,
            Err(e) => {
                tracing::debug!("read failed {:?}", e);
                return Err(ErrorKind::ReadFailed {
                    changeset,
                    path: path.to_owned(),
                    token,
                })?;
            }
        };
        Ok(data_for_node)
    }

    fn changeset_store_info(
        &self,
        changeset: Node,
    ) -> Result<Option<StoreInfo>, Error<LocalToken>> {
        let branch = self.branch(changeset)?;
        Ok(Some(StoreInfo {
            changeset,
            share_source: self.repo.working_directory_path().join(".hg"),
            narrow_patterns: narrow::raw_store_patterns(&self.repo)?,
            has_sparse: self.repo.has_sparse(),
            branch,
        }))
    }
}

self_cell!(
    /// Allows for the creation of an iterator over a [`Manifest`] inside the
    /// same struct.
    pub struct ManifestRefIterator {
        owner: Manifest,
        #[covariant]
        dependent: ChangesetFilesIterator,
    }
);

/// An implementation of [`ChangesetFiles`] for a local repository
pub struct ChangesetFilesIterator<'manifest> {
    inner: Vec<FileInfo<'manifest, LocalToken>>,
}

impl ChangesetFiles<LocalToken> for ManifestRefIterator {
    fn iter(&self) -> impl Iterator<Item = FileInfo<'_, LocalToken>> {
        self.borrow_dependent().inner.iter().copied()
    }

    fn len(&self) -> usize {
        self.borrow_dependent().inner.len()
    }

    fn is_empty(&self) -> bool {
        self.borrow_dependent().inner.is_empty()
    }
}

self_cell!(
    /// Allows for the creation of an iterator over two [`Manifest`] inside the
    /// same struct.
    pub struct ManifestRefDiffIterator {
        owner: (Manifest, Manifest),
        #[covariant]
        dependent: ChangesetFilesDiffIterator,
    }
);

/// An implementation of [`ChangesetFilesDiff`] for a local repository
pub struct ChangesetFilesDiffIterator<'manifests> {
    inner: Vec<FileChangeInfo<'manifests, LocalToken>>,
}

impl ChangesetFilesDiff<LocalToken> for ManifestRefDiffIterator {
    fn iter_diff(
        &self,
    ) -> impl Iterator<Item = FileChangeInfo<'_, LocalToken>> {
        self.borrow_dependent().inner.iter().copied()
    }
}

/// An implementation of [`FileToken`] for a local repository
#[derive(Debug, Clone, Copy)]
pub struct LocalToken(pub Node);

impl FileToken for LocalToken {}
