//! Data structures for accessing and manipulating manifests.

// TODO: Consolidate with similar manifest parsing code in manifest.rs.
// For now it's separate because it started out as a port of
// mercurial/cext/manifest.c, and is currently only used from Python.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::btree_map::Entry;
use std::io::Write;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::OnceLock;

use memchr::memchr_iter;

use crate::Node;
use crate::dirstate::dirs_multiset::DirsMultiset;
use crate::dyn_bytes::DynBytes;
use crate::revlog::RevlogError;
use crate::revlog::inner_revlog::CoreRevisionBuffer;
use crate::revlog::inner_revlog::RevisionBuffer;
use crate::revlog::manifest::DecodedManifestEntry;
use crate::revlog::manifest::ManifestEntry;
use crate::revlog::manifest::ManifestFlags;
use crate::revlog::node::HEX_NODE_LENGTH;
use crate::revlog::node::NODE_BYTES_LENGTH;
use crate::utils::hg_path::HgPath;
use crate::utils::hg_path::HgPathBuf;
use crate::utils::hg_path::HgPathError;
use crate::utils::u_u16;
use crate::utils::u_u32;
use crate::utils::u16_u;
use crate::utils::u32_u;

/// Size of the null byte that separates the path from the node.
const NULL_SIZE: usize = 1;

/// Size of the newline that ends a line.
const NEWLINE_SIZE: usize = 1;

/// Size of the flag after the node, when there is one.
const FLAG_SIZE: usize = 1;

/// The longest path that a manifest can hold, so that the length of each of
/// its lines, whatever the flags, fits in [`Line::len`]. File systems limit
/// paths to much less.
pub const MAX_PATH_LENGTH: usize =
    u16::MAX as usize - NULL_SIZE - HEX_NODE_LENGTH - FLAG_SIZE - NEWLINE_SIZE;

/// Minimum length of a manifest line (1 byte path, \0, node, \n).
const MINIMUM_LINE_LENGTH: usize =
    1 + NULL_SIZE + HEX_NODE_LENGTH + NEWLINE_SIZE;

/// A guess at the average length of a line in a manifest. We divide the text
/// size by this to choose a capacity for [`ManifestDict::lines`].
const AVG_LINE_LENGTH_GUESS: usize =
    30 + NULL_SIZE + HEX_NODE_LENGTH + NEWLINE_SIZE;

/// How many files a matcher must name for iterating over the whole manifest
/// to be cheaper than looking up each of them, as in
/// `manifestdict._filesfastpath`.
const FILES_FAST_PATH_MAX: usize = 100;

/// The matcher operations that [`ManifestDict`] needs.
///
/// It exists, rather than using [`crate::matchers::Matcher`], because the
/// Python bindings have to support matchers written in Python, where every call
/// can raise.
pub trait ManifestMatcher {
    /// Errors from calling into the matcher.
    type Error;

    /// Returns true if the matcher matches all paths.
    fn always(&self) -> Result<bool, Self::Error>;

    /// Returns true if the matcher matches exactly [`Self::files`].
    fn is_exact(&self) -> Result<bool, Self::Error>;

    /// Returns true if the matcher matches [`Self::files`] and everything
    /// under them.
    fn is_prefix(&self) -> Result<bool, Self::Error>;

    /// Returns the paths that the matcher explicitly names.
    fn files(&self) -> Result<Vec<HgPathBuf>, Self::Error>;

    /// Returns true if the matcher matches `path`.
    fn matches(&self, path: &HgPath) -> Result<bool, Self::Error>;
}

/// The result of [`ManifestDict::walk`].
pub enum Walk {
    /// The matcher matches every path in the manifest, which the caller can
    /// iterate over lazily.
    All,
    /// The matcher matches some paths.
    Paths {
        /// The paths that the matcher matches, in order.
        matched: Vec<HgPathBuf>,
        /// The paths that the matcher explicitly names but the manifest does
        /// not have, in order. Those that are not directories either
        /// ([`ManifestDict::has_dir`]) are missing, and `manifestdict.walk`
        /// reports them after the matched paths.
        unseen: Vec<HgPathBuf>,
    },
}

/// Errors for corrupt manifests.
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// The `nodelen` value is not [`NODE_BYTES_LENGTH`].
    UnsupportedNodeLength(usize),
    /// Manifest does not end with a newline.
    NoTrailingNewline,
    /// Manifest has a line with an empty path.
    EmptyPath,
    /// Manifest has a line whose length (including newline) is too short to
    /// be valid.
    LineTooShort(usize),
    /// Manifest has a path of this length, longer than [`MAX_PATH_LENGTH`].
    PathTooLong(usize),
    /// The paths in the manifest are not in ascending order.
    NotSorted,
    /// A line in the manifest is invalid for some other reason.
    InvalidLine,
}

/// Information about a line in the manifest full text.
#[derive(Copy, Clone)]
struct Line {
    /// Offset of the start of the line.
    offset: u32,
    /// Length of the path, in bytes. At most [`MAX_PATH_LENGTH`].
    path_len: u16,
    /// Flags after the node, or empty.
    flags: ManifestFlags,
}

impl Line {
    /// Returns the length of the line, including the newline.
    fn len(&self) -> usize {
        line_len(u16_u(self.path_len), self.flags)
    }

    /// Reads this line from the manifest's full text.
    fn read<'manifest>(
        &self,
        data: &'manifest [u8],
    ) -> ManifestEntry<'manifest> {
        let i = u32_u(self.offset);
        let n = u16_u(self.path_len);
        let path = HgPath::new(&data[i..][..n]);
        let hex_node_id = &data[i + n + NULL_SIZE..][..HEX_NODE_LENGTH];
        ManifestEntry { path, hex_node_id, flags: self.flags }
    }

    /// Reads only this line's path from the manifest's full text.
    fn read_path<'manifest>(&self, data: &'manifest [u8]) -> &'manifest HgPath {
        let i = u32_u(self.offset);
        HgPath::new(&data[i..][..u16_u(self.path_len)])
    }
}

/// A manifest backed by the full text that keeps track of modifications.
#[derive(Clone)]
pub struct ManifestDict {
    /// The full text of the manifest.
    ///
    /// TODO: Consider extracting [`crate::segmented_bytes::CachedExtent`] and
    /// reusing it here since it's exactly what we need. `DynBytes` uses `Box`
    /// instead of `Arc`, so we have to wrap the whole thing again in `Arc`.
    data: Arc<DynBytes<'static>>,
    /// Lines parsed from [`Self::data`].
    lines: Arc<Vec<Line>>,
    /// In-memory edits on top of [`Self::lines`], keyed by path.
    edits: BTreeMap<HgPathBuf, Edit>,
    /// Number of entries in the manifest after [`Self::edits`].
    num_entries: usize,
    /// Size of the manifest text in bytes after [`Self::edits`].
    num_bytes: usize,
    /// Cache for [`Self::dirs`], kept up to date by [`Self::set`] and
    /// [`Self::remove`]. Copies share it until they change.
    dirs: OnceLock<Arc<DirsMultiset>>,
}

/// An edit to a manifest.
#[derive(Copy, Clone)]
struct Edit {
    /// Index in [`ManifestDict::lines`] that the operation applies to.
    index: usize,
    /// What the edit does at [`Self::index`].
    operation: Operation,
}

/// What an [`Edit`] does at its index.
#[derive(Copy, Clone)]
enum Operation {
    /// Insert a new entry before the line at the index.
    Insert(FileState),
    /// Replace the line at the index.
    Update(FileState),
    /// Remove the line at the index.
    Remove,
}

/// A manifest entry without the path.
#[derive(Copy, Clone)]
struct FileState {
    /// Path's filelog node.
    node: Node,
    /// Path's flags.
    flags: ManifestFlags,
}

impl FileState {
    fn entry<'a>(&self, path: &'a HgPath) -> DecodedManifestEntry<'a> {
        DecodedManifestEntry { path, node: self.node, flags: self.flags }
    }
}

impl ManifestDict {
    /// Creates a new `ManifestDict`. Returns an error if `nodelen` is not
    /// `NODE_BYTES_LENGTH`, or if the manifest data is invalid.
    pub fn new(
        nodelen: usize,
        data: impl Deref<Target = [u8]> + Send + Sync + 'static,
    ) -> Result<Self, ManifestError> {
        let data = DynBytes::new(Box::new(data));
        let lines = Self::parse_lines(nodelen, &data)?;
        let num_entries = lines.len();
        let num_bytes = data.len();
        Ok(Self {
            data: Arc::new(data),
            lines: Arc::new(lines),
            edits: BTreeMap::new(),
            num_entries,
            num_bytes,
            dirs: OnceLock::new(),
        })
    }

    /// Returns the number of entries in the manifest.
    pub fn len(&self) -> usize {
        self.num_entries
    }

    /// Returns true if the manifest is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns true if the manifest has been modified in memory.
    ///
    /// This does not necessarily mean that [`Self::compact`] will be different
    /// from the original manifest, since overwriting a path with the same
    /// `(node, flags)` as it had before still makes it dirty.
    pub fn is_dirty(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Returns the manifest text, or `None` if [`Self::is_dirty`].
    pub fn clean_text(&self) -> Option<&[u8]> {
        if self.is_dirty() {
            None
        } else {
            Some(&self.data)
        }
    }

    /// Returns how many bytes [`Self::write_text`] writes.
    pub fn text_len(&self) -> usize {
        self.num_bytes
    }

    /// Returns an iterator over manifest entries.
    pub fn iter(&self) -> ManifestDictIter<'_> {
        ManifestDictIter { raw: self.raw_iter() }
    }

    /// Returns an iterator over the paths in the manifest. Unlike
    /// [`Self::iter`], this does not decode the rest of each entry.
    pub fn iter_paths(&self) -> ManifestDictPathIter<'_> {
        ManifestDictPathIter { raw: self.raw_iter() }
    }

    /// Returns an iterator over manifest entries, without decoding.
    fn raw_iter(&self) -> RawIter<'_> {
        let mut iter_edits = self.edits.iter();
        let next_edit = iter_edits.next().map(|t| (t.0.as_ref(), *t.1));
        RawIter { inner: self, index: 0, iter_edits, next_edit }
    }

    /// Returns a new manifest containing entries whose path satisfies
    /// `predicate`.
    fn filter<E>(
        &self,
        mut predicate: impl FnMut(&HgPath) -> Result<bool, E>,
    ) -> Result<Self, E> {
        let mut data = CoreRevisionBuffer::new();
        let mut writer = TextWriter::new(&mut data, 0);
        for entry in self.raw_iter() {
            if predicate(entry.path(&self.data))? {
                writer.write_entry(entry, &self.data);
            }
        }
        let lines = writer.finish();
        Ok(Self::from_written_text(data.finish(), lines))
    }

    /// Returns a copy containing only the entries for `paths`, which must be
    /// sorted and deduplicated. Paths that are not in the manifest are
    /// skipped.
    fn subset<'a>(&self, paths: impl IntoIterator<Item = &'a HgPath>) -> Self {
        let mut data = CoreRevisionBuffer::new();
        let mut writer = TextWriter::new(&mut data, 0);
        for path in paths {
            if let Some(entry) = self.raw_get(path) {
                writer.write_entry(entry, &self.data);
            }
        }
        let lines = writer.finish();
        Self::from_written_text(data.finish(), lines)
    }

    /// Returns a copy containing only entries that `matcher` matches.
    pub fn matching<M: ManifestMatcher>(
        &self,
        matcher: &M,
    ) -> Result<Self, M::Error> {
        if matcher.always()? {
            return Ok(self.clone());
        }
        match self.matcher_files_fast_path(matcher)? {
            Some(files) => Ok(self.subset(files.iter().map(HgPathBuf::as_ref))),
            None => self.filter(|path| matcher.matches(path)),
        }
    }

    /// Returns the manifest's paths that `matcher` matches, which are the
    /// paths of `self.matching(matcher)?`, along with the paths it names that
    /// the manifest does not have.
    pub fn walk<M: ManifestMatcher>(
        &self,
        matcher: &M,
    ) -> Result<Walk, M::Error> {
        if matcher.always()? {
            return Ok(Walk::All);
        }
        // Avoid the whole walk if we're only looking for specific files. Like
        // manifestdict, we don't report the missing ones then.
        if let Some(files) = self.matcher_files_fast_path(matcher)? {
            let matched = files.into_iter().filter(|f| self.contains(f));
            let matched = matched.collect();
            return Ok(Walk::Paths { matched, unseen: Vec::new() });
        }
        let mut unseen: BTreeSet<HgPathBuf> =
            matcher.files()?.into_iter().collect();
        // For dirstate.walk, `files = [b'']` means "walk the whole tree", so
        // it is never missing.
        unseen.remove(HgPath::new(b""));
        let mut matched = Vec::new();
        for path in self.iter_paths() {
            unseen.remove(path);
            if matcher.matches(path)? {
                matched.push(path.to_owned());
            }
        }
        let unseen = unseen.into_iter().collect();
        Ok(Walk::Paths { matched, unseen })
    }

    /// Returns the paths in `self` that are not in `other`.
    pub fn files_not_in(&self, other: &Self) -> Vec<HgPathBuf> {
        // Both manifests are sorted, so walk them together rather than
        // looking up each path in `other`.
        let mut result = Vec::new();
        let mut others = other.iter_paths();
        let mut next_other = others.next();
        for path in self.iter_paths() {
            while next_other.is_some_and(|other| other < path) {
                next_other = others.next();
            }
            if next_other != Some(path) {
                result.push(path.to_owned());
            }
        }
        result
    }

    /// Returns the paths that `matcher` matches in `self` but not in `other`.
    pub fn files_not_in_matching<M: ManifestMatcher>(
        &self,
        other: &Self,
        matcher: &M,
    ) -> Result<Vec<HgPathBuf>, M::Error> {
        let matched = self.matching(matcher)?;
        let other_matched = other.matching(matcher)?;
        Ok(matched.files_not_in(&other_matched))
    }

    /// If iterating over `matcher`'s files is correct and likely faster than
    /// iterating over the whole manifest, returns those files sorted and
    /// deduplicated. Otherwise returns `None`.
    fn matcher_files_fast_path<M: ManifestMatcher>(
        &self,
        matcher: &M,
    ) -> Result<Option<BTreeSet<HgPathBuf>>, M::Error> {
        let files = matcher.files()?;
        if files.len() >= FILES_FAST_PATH_MAX {
            return Ok(None);
        }
        let usable = matcher.is_exact()?
            || (matcher.is_prefix()?
                && files.iter().all(|path| self.contains(path)));
        Ok(usable.then(|| files.into_iter().collect()))
    }

    /// Creates a manifest with no pending edits from text and its line
    /// table, as [`TextWriter`] wrote them.
    fn from_written_text(data: Vec<u8>, lines: TextLines) -> Self {
        let TextLines(lines) = lines;
        let num_entries = lines.len();
        let num_bytes = data.len();
        Self {
            data: Arc::new(DynBytes::new(Box::new(data))),
            lines: Arc::new(lines),
            edits: BTreeMap::new(),
            num_entries,
            num_bytes,
            dirs: OnceLock::new(),
        }
    }

    /// Returns an iterator over the differences from `self` to `other`.
    /// If `clean` is true, includes entries that are the same in both.
    pub fn diff<'a>(
        &'a self,
        other: &'a Self,
        clean: bool,
    ) -> ManifestDictDiffIter<'a> {
        ManifestDictDiffIter {
            left: self.raw_iter(),
            right: other.raw_iter(),
            next_left: None,
            next_right: None,
            advance_left: true,
            advance_right: true,
            clean,
        }
    }

    /// Returns true if the manifest contains the given path.
    pub fn contains(&self, path: &HgPath) -> bool {
        self.raw_get(path).is_some()
    }

    /// Looks up a path in the manifest, without decoding.
    fn raw_get(&self, path: &HgPath) -> Option<RawEntry<'_>> {
        // Use get_key_value to make the lifetime attached to the path in the
        // ManifestDict, not the lifetime of the path parameter.
        if let Some((path, edit)) = self.edits.get_key_value(path) {
            return match edit.operation {
                Operation::Insert(state) | Operation::Update(state) => {
                    Some(RawEntry::Edited(path, state))
                }
                Operation::Remove => None,
            };
        }
        let index = Self::binary_search(&self.lines, &self.data, path).ok()?;
        Some(RawEntry::Line(self.lines[index]))
    }

    /// Looks up a path in the manifest.
    pub fn get(
        &self,
        path: &HgPath,
    ) -> Result<Option<DecodedManifestEntry<'_>>, RevlogError> {
        self.raw_get(path).map(|entry| entry.decode(&self.data)).transpose()
    }

    /// Returns the flags for `path`, or empty if it is not in the manifest.
    pub fn flags(&self, path: &HgPath) -> ManifestFlags {
        match self.raw_get(path) {
            Some(entry) => entry.flags(),
            None => ManifestFlags::EMPTY,
        }
    }

    /// Maps `path` to `(node, flags)` in the manifest.
    /// Returns true if it overwrote an existing path.
    ///
    /// `path` must be at most [`MAX_PATH_LENGTH`] bytes long.
    pub fn set(
        &mut self,
        path: &HgPath,
        node: Node,
        flags: ManifestFlags,
    ) -> bool {
        let state = FileState { node, flags };
        let old_size = match self.edits.entry(path.to_owned()) {
            Entry::Vacant(entry) => {
                match Self::binary_search(&self.lines, &self.data, path) {
                    Ok(index) => {
                        entry.insert(Edit {
                            index,
                            operation: Operation::Update(state),
                        });
                        Some(self.lines[index].len())
                    }
                    Err(index) => {
                        entry.insert(Edit {
                            index,
                            operation: Operation::Insert(state),
                        });
                        None
                    }
                }
            }
            Entry::Occupied(mut entry) => {
                let operation = &mut entry.get_mut().operation;
                match operation {
                    Operation::Insert(s) | Operation::Update(s) => {
                        let old_size = line_len(path.len(), s.flags);
                        *s = state;
                        Some(old_size)
                    }
                    Operation::Remove => {
                        *operation = Operation::Update(state);
                        None
                    }
                }
            }
        };
        if let Some(old_size) = old_size {
            self.num_bytes =
                self.num_bytes.checked_sub(old_size).expect("should be >= 0");
        } else {
            self.num_entries += 1;
            self.add_to_dirs(path);
        }
        self.num_bytes += line_len(path.len(), flags);
        old_size.is_some()
    }

    /// Maps `path` to `node`, keeping the flags it already had (or empty if it
    /// was not in the manifest). Returns true if it overwrote an existing
    /// path.
    pub fn set_node(&mut self, path: &HgPath, node: Node) -> bool {
        let flags = self.flags(path);
        self.set(path, node, flags)
    }

    /// Sets the flags for `path`, keeping the node it already had.
    /// Returns false if `path` is not in the manifest.
    pub fn set_flags(
        &mut self,
        path: &HgPath,
        flags: ManifestFlags,
    ) -> Result<bool, RevlogError> {
        let Some(entry) = self.get(path)? else {
            return Ok(false);
        };
        let node = entry.node;
        self.set(path, node, flags);
        Ok(true)
    }

    /// Removes `path` from the manifest. Returns true if it was found.
    pub fn remove(&mut self, path: &HgPath) -> bool {
        let old_size = match self.edits.entry(path.to_owned()) {
            Entry::Vacant(entry) => {
                match Self::binary_search(&self.lines, &self.data, path) {
                    Ok(index) => {
                        entry.insert(Edit {
                            index,
                            operation: Operation::Remove,
                        });
                        Some(self.lines[index].len())
                    }
                    Err(_) => None,
                }
            }
            Entry::Occupied(mut entry) => {
                let operation = &mut entry.get_mut().operation;
                match operation {
                    // Path was inserted in memory. Undo that.
                    Operation::Insert(s) => {
                        let old_size = line_len(path.len(), s.flags);
                        entry.remove();
                        Some(old_size)
                    }
                    // Path was updated in memory. Turn it into a removal.
                    Operation::Update(s) => {
                        let old_size = line_len(path.len(), s.flags);
                        *operation = Operation::Remove;
                        Some(old_size)
                    }
                    // Path is already removed.
                    Operation::Remove => None,
                }
            }
        };
        if let Some(old_size) = old_size {
            self.num_entries =
                self.num_entries.checked_sub(1).expect("should be >= 0");
            self.num_bytes =
                self.num_bytes.checked_sub(old_size).expect("should be >= 0");
            self.remove_from_dirs(path);
        }
        old_size.is_some()
    }

    /// Returns the multiset of directories that contain the manifest's paths.
    ///
    /// This fails if a path has consecutive slashes, which [`Self::set`]
    /// accepts.
    pub fn dirs(&self) -> Result<&DirsMultiset, HgPathError> {
        if let Some(dirs) = self.dirs.get() {
            return Ok(dirs);
        }
        let mut dirs = DirsMultiset::default();
        for path in self.iter_paths() {
            dirs.add_path(path)?;
        }
        Ok(self.dirs.get_or_init(|| Arc::new(dirs)))
    }

    /// Returns true if `dir` contains any of the manifest's paths.
    pub fn has_dir(&self, dir: &HgPath) -> Result<bool, HgPathError> {
        Ok(self.dirs()?.contains(dir))
    }

    /// Records in [`Self::dirs`] that `path` was added, if it is populated.
    fn add_to_dirs(&mut self, path: &HgPath) {
        let Some(dirs) = self.dirs.get_mut() else {
            return;
        };
        if Arc::make_mut(dirs).add_path(path).is_err() {
            // Give up on keeping the cache up to date. It will be rebuilt on
            // the next call to `dirs`, and fail with the same error.
            self.dirs = OnceLock::new();
        }
    }

    /// Records in [`Self::dirs`] that `path` was removed, if it is populated.
    fn remove_from_dirs(&mut self, path: &HgPath) {
        let Some(dirs) = self.dirs.get_mut() else {
            return;
        };
        Arc::make_mut(dirs)
            .delete_path(path)
            .expect("a populated cache has every path of the manifest");
    }

    /// Parses all lines of a manifest.
    fn parse_lines(
        nodelen: usize,
        data: &[u8],
    ) -> Result<Vec<Line>, ManifestError> {
        if nodelen != NODE_BYTES_LENGTH {
            return Err(ManifestError::UnsupportedNodeLength(nodelen));
        }
        match data.last() {
            None | Some(&b'\n') => {}
            _ => return Err(ManifestError::NoTrailingNewline),
        }
        let mut lines = Vec::with_capacity(data.len() / AVG_LINE_LENGTH_GUESS);
        let mut start = 0;
        let mut prev_path = HgPath::new(b"");
        for end in memchr_iter(b'\n', data) {
            let line = Self::parse_one_line(start, &data[start..end])?;
            let path = line.read_path(data);
            if path <= prev_path {
                return Err(ManifestError::NotSorted);
            }
            prev_path = path;
            lines.push(line);
            start = end + 1;
        }
        Ok(lines)
    }

    /// Parses one line of a manifest (excluding the newline).
    fn parse_one_line(
        offset: usize,
        str: &[u8],
    ) -> Result<Line, ManifestError> {
        if str.first() == Some(&b'\0') {
            return Err(ManifestError::EmptyPath);
        }
        let len = str.len() + NEWLINE_SIZE;
        if len < MINIMUM_LINE_LENGTH {
            return Err(ManifestError::LineTooShort(len));
        }
        let last = str.last().expect("already checked minimum length");
        let flags =
            ManifestFlags::from_byte(*last).unwrap_or(ManifestFlags::EMPTY);
        let path_len = len - line_len(0, flags);
        if path_len > MAX_PATH_LENGTH {
            return Err(ManifestError::PathTooLong(path_len));
        }
        if str[path_len] != b'\0' {
            return Err(ManifestError::InvalidLine);
        }
        Ok(Line { offset: u_u32(offset), path_len: u_u16(path_len), flags })
    }

    /// Binary searches `lines` for `path`, returning `Ok(index)` if found.
    /// Returns `Err(insertion_index)` if not found. Takes the fields rather
    /// than `&self` so it can be called while `edits` is mutably borrowed.
    fn binary_search(
        lines: &[Line],
        data: &[u8],
        path: &HgPath,
    ) -> Result<usize, usize> {
        // We don't use `binary_search_by` because it selects each half without
        // branching, so the processor has to wait for a comparison before it
        // can load the next line and its path, which are rarely in its cache.
        // With a branch, it guesses the result and starts loading.
        let (mut start, mut end) = (0, lines.len());
        while start < end {
            let middle = start.midpoint(end);
            match lines[middle].read_path(data).cmp(path) {
                Ordering::Less => start = middle + 1,
                Ordering::Equal => return Ok(middle),
                Ordering::Greater => end = middle,
            }
        }
        Err(start)
    }

    /// If necessary, rewrites the manifest with changes applied.
    /// Returns the full text.
    pub fn compact(&mut self) -> &[u8] {
        if !self.is_dirty() {
            return &self.data;
        }
        let mut new_data = CoreRevisionBuffer::new();
        new_data.resize(self.num_bytes);
        let new_lines = self.write_text(&mut new_data);
        self.adopt_text(new_data.finish(), new_lines);
        &self.data
    }

    /// Replaces the manifest text with `data` and `lines`, which must be what
    /// [`Self::write_text`] wrote and returned.
    pub fn adopt_text(
        &mut self,
        data: impl Deref<Target = [u8]> + Send + Sync + 'static,
        lines: TextLines,
    ) {
        let TextLines(lines) = lines;
        self.data = Arc::new(DynBytes::new(Box::new(data)));
        self.lines = Arc::new(lines);
        self.edits.clear();
        assert_eq!(self.data.len(), self.num_bytes);
        assert_eq!(self.lines.len(), self.num_entries);
    }

    /// Writes the manifest text, with in-memory changes applied, to `out`,
    /// which must be empty and receives [`Self::text_len`] bytes. Returns the
    /// line table of what it wrote.
    pub fn write_text<B: RevisionBuffer + ?Sized>(
        &self,
        out: &mut B,
    ) -> TextLines {
        let mut writer = TextWriter::new(out, self.num_entries);
        let mut old_line_cursor = 0;
        // Edits are sorted by path. Where several share an index, the inserts
        // come first (because their paths sort before the existing line) and at
        // most one update or remove follows.
        for (path, &Edit { index, operation }) in &self.edits {
            if old_line_cursor < index {
                // Copy untouched lines before the edit.
                let lines = &self.lines[old_line_cursor..index];
                writer.copy_lines(lines, &self.data);
                old_line_cursor = index;
            }
            match operation {
                Operation::Insert(state) | Operation::Update(state) => {
                    writer.write_line(path, state);
                }
                Operation::Remove => {}
            }
            match operation {
                Operation::Insert(_) => {}
                Operation::Update(_) | Operation::Remove => {
                    // There can be at most one Update or Remove per line.
                    debug_assert_eq!(old_line_cursor, index);
                    // Prevent the old line from being copied.
                    old_line_cursor += 1;
                }
            }
        }
        if old_line_cursor < self.lines.len() {
            // Copy the rest of the untouched lines.
            writer.copy_lines(&self.lines[old_line_cursor..], &self.data);
        }
        writer.finish()
    }
}

/// The length of a manifest line, including the newline.
fn line_len(path_len: usize, flags: ManifestFlags) -> usize {
    let flag_size = if flags.is_empty() { 0 } else { FLAG_SIZE };
    path_len + NULL_SIZE + HEX_NODE_LENGTH + flag_size + NEWLINE_SIZE
}

/// The line table of text that [`ManifestDict::write_text`] wrote, to hand
/// back to [`ManifestDict::adopt_text`].
pub struct TextLines(Vec<Line>);

/// Writes manifest text and builds its line table.
struct TextWriter<'a, B: ?Sized> {
    /// Where the text goes.
    out: &'a mut B,
    /// How many bytes were written to [`Self::out`].
    offset: usize,
    /// The position of each line in [`Self::out`].
    lines: Vec<Line>,
}

impl<'a, B: RevisionBuffer + ?Sized> TextWriter<'a, B> {
    /// Creates a writer that writes to `out`, which must be empty, with room
    /// for `capacity` lines in the line table.
    fn new(out: &'a mut B, capacity: usize) -> Self {
        Self { out, offset: 0, lines: Vec::with_capacity(capacity) }
    }

    /// Writes the line for `path` in state `state`.
    fn write_line(&mut self, path: &HgPath, state: FileState) {
        let flags = state.flags;
        let mut hex = [0; HEX_NODE_LENGTH];
        write!(&mut hex[..], "{:x}", state.node)
            .expect("a node is HEX_NODE_LENGTH hex digits");
        self.out.extend_from_slice(path.as_bytes());
        self.out.extend_from_slice(b"\0");
        self.out.extend_from_slice(&hex);
        if let Some(byte) = flags.as_byte() {
            self.out.extend_from_slice(&[byte]);
        }
        self.out.extend_from_slice(b"\n");
        let path_len = u_u16(path.len());
        let line = Line { offset: u_u32(self.offset), path_len, flags };
        self.lines.push(line);
        self.offset += line.len();
    }

    /// Copies `lines` (must be nonempty and contiguous) out of `data`, the
    /// text they come from.
    fn copy_lines(&mut self, lines: &[Line], data: &[u8]) {
        debug_assert!(!lines.is_empty());
        let first = lines[0];
        let last = lines[lines.len() - 1];
        let start = u32_u(first.offset);
        let end = u32_u(last.offset) + last.len();
        for &line in lines {
            let offset = self.offset + u32_u(line.offset) - start;
            self.lines.push(Line { offset: u_u32(offset), ..line });
        }
        self.out.extend_from_slice(&data[start..end]);
        self.offset += end - start;
    }

    /// Writes `entry`, copying its line out of `data` if it comes from there.
    fn write_entry(&mut self, entry: RawEntry<'_>, data: &[u8]) {
        match entry {
            RawEntry::Line(line) => self.copy_lines(&[line], data),
            RawEntry::Edited(path, state) => self.write_line(path, state),
        }
    }

    /// Returns the line table of the text written.
    fn finish(self) -> TextLines {
        TextLines(self.lines)
    }
}

/// An entry as stored in a [`ManifestDict`], before decoding.
#[derive(Copy, Clone)]
enum RawEntry<'a> {
    /// An entry from [`ManifestDict::data`].
    Line(Line),
    /// An entry from [`ManifestDict::edits`].
    Edited(&'a HgPath, FileState),
}

impl<'a> RawEntry<'a> {
    /// Returns the path, without decoding the rest of the entry.
    fn path(&self, data: &'a [u8]) -> &'a HgPath {
        match self {
            Self::Line(line) => line.read_path(data),
            Self::Edited(path, _) => path,
        }
    }

    /// Returns the flags, without decoding the rest of the entry.
    fn flags(&self) -> ManifestFlags {
        match self {
            Self::Line(line) => line.flags,
            Self::Edited(_, state) => state.flags,
        }
    }

    /// Decodes the entry.
    // Without inlining, iterating is about 10% slower and diffing about 30%
    // slower now that `get` also calls this.
    #[inline]
    fn decode(
        &self,
        data: &'a [u8],
    ) -> Result<DecodedManifestEntry<'a>, RevlogError> {
        match self {
            Self::Line(line) => line.read(data).decode(),
            Self::Edited(path, state) => Ok(state.entry(path)),
        }
    }

    /// Returns true if this entry has the same node and flags as `other`,
    /// which comes from a manifest whose text is `other_data`.
    fn same_state(
        &self,
        data: &[u8],
        other: &Self,
        other_data: &[u8],
    ) -> Result<bool, RevlogError> {
        match (self, other) {
            // Both are in their manifest's text, so compare that rather than
            // decoding the nodes. Mercurial always writes lowercase hex, and
            // the C implementation compares the text too.
            (Self::Line(line), Self::Line(other_line)) => {
                let entry = line.read(data);
                let other_entry = other_line.read(other_data);
                Ok(entry.flags == other_entry.flags
                    && entry.hex_node_id == other_entry.hex_node_id)
            }
            _ => {
                let entry = self.decode(data)?;
                let other_entry = other.decode(other_data)?;
                Ok(entry.node == other_entry.node
                    && entry.flags == other_entry.flags)
            }
        }
    }
}

/// An iterator over manifest entries, without decoding.
struct RawIter<'a> {
    inner: &'a ManifestDict,
    index: usize,
    iter_edits: std::collections::btree_map::Iter<'a, HgPathBuf, Edit>,
    next_edit: Option<(&'a HgPath, Edit)>,
}

impl<'a> Iterator for RawIter<'a> {
    type Item = RawEntry<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let len = self.inner.lines.len();
        loop {
            let i = self.index;
            if let Some((path, Edit { index, operation })) = self.next_edit
                && i == index
            {
                self.next_edit =
                    self.iter_edits.next().map(|t| (t.0.as_ref(), *t.1));
                match operation {
                    Operation::Insert(state) => {
                        return Some(RawEntry::Edited(path, state));
                    }
                    Operation::Update(state) => {
                        self.index += 1;
                        return Some(RawEntry::Edited(path, state));
                    }
                    Operation::Remove => {
                        self.index += 1;
                        continue;
                    }
                }
            }
            if i == len {
                break;
            }
            self.index += 1;
            return Some(RawEntry::Line(self.inner.lines[i]));
        }
        None
    }
}

/// An iterator over the paths in a manifest.
pub struct ManifestDictPathIter<'a> {
    raw: RawIter<'a>,
}

impl<'a> Iterator for ManifestDictPathIter<'a> {
    type Item = &'a HgPath;

    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.raw.next()?;
        Some(entry.path(&self.raw.inner.data))
    }
}

/// An iterator over manifest entries.
pub struct ManifestDictIter<'a> {
    raw: RawIter<'a>,
}

impl<'a> Iterator for ManifestDictIter<'a> {
    type Item = Result<DecodedManifestEntry<'a>, RevlogError>;

    fn next(&mut self) -> Option<Self::Item> {
        let entry = self.raw.next()?;
        Some(entry.decode(&self.raw.inner.data))
    }
}

/// A difference between two manifests at one path.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum ManifestDictDiffItem<'a> {
    /// The path is only in the left manifest.
    Removed(DecodedManifestEntry<'a>),
    /// The path is only in the right manifest.
    Added(DecodedManifestEntry<'a>),
    /// The path is in both manifests, with a different node or flags.
    Changed(DecodedManifestEntry<'a>, DecodedManifestEntry<'a>),
    /// The path is the same in both manifests. Only yielded if `clean` was
    /// passed to [`ManifestDict::diff`].
    Clean(&'a HgPath),
}

/// An iterator over the differences between two manifests.
///
/// It compares the entries without decoding them, so that it only decodes
/// the ones it yields.
pub struct ManifestDictDiffIter<'a> {
    left: RawIter<'a>,
    right: RawIter<'a>,
    next_left: Option<RawEntry<'a>>,
    next_right: Option<RawEntry<'a>>,
    advance_left: bool,
    advance_right: bool,
    clean: bool,
}

impl<'a> ManifestDictDiffIter<'a> {
    /// Returns the text that the entries of [`Self::left`] point into.
    fn left_data(&self) -> &'a [u8] {
        &self.left.inner.data
    }

    /// Returns the text that the entries of [`Self::right`] point into.
    fn right_data(&self) -> &'a [u8] {
        &self.right.inner.data
    }

    /// Compares two entries that have the same path. Returns `None` if they
    /// are the same and [`Self::clean`] is false.
    fn compare(
        &self,
        left: RawEntry<'a>,
        right: RawEntry<'a>,
    ) -> Result<Option<ManifestDictDiffItem<'a>>, RevlogError> {
        let (left_data, right_data) = (self.left_data(), self.right_data());
        if !left.same_state(left_data, &right, right_data)? {
            let left = left.decode(left_data)?;
            let right = right.decode(right_data)?;
            return Ok(Some(ManifestDictDiffItem::Changed(left, right)));
        }
        let path = left.path(left_data);
        Ok(self.clean.then_some(ManifestDictDiffItem::Clean(path)))
    }
}

// TODO: This is at least the fourth implementation of manifest diffing we have.
// At some point we should unify it with the diffing done for hg update, and
// the diffing done for computing deltas.
impl<'a> Iterator for ManifestDictDiffIter<'a> {
    type Item = Result<ManifestDictDiffItem<'a>, RevlogError>;

    fn next(&mut self) -> Option<Self::Item> {
        use ManifestDictDiffItem::Added;
        use ManifestDictDiffItem::Removed;
        loop {
            if self.advance_left {
                self.next_left = self.left.next();
                self.advance_left = false;
            }
            if self.advance_right {
                self.next_right = self.right.next();
                self.advance_right = false;
            }
            let (left_data, right_data) = (self.left_data(), self.right_data());
            let mut take_left = |left: RawEntry<'a>| {
                self.advance_left = true;
                left.decode(left_data).map(Removed)
            };
            let mut take_right = |right: RawEntry<'a>| {
                self.advance_right = true;
                right.decode(right_data).map(Added)
            };
            let item = match (self.next_left, self.next_right) {
                (None, None) => return None,
                (Some(left), None) => take_left(left),
                (None, Some(right)) => take_right(right),
                (Some(left), Some(right)) => {
                    match left.path(left_data).cmp(right.path(right_data)) {
                        Ordering::Less => take_left(left),
                        Ordering::Greater => take_right(right),
                        Ordering::Equal => {
                            self.advance_left = true;
                            self.advance_right = true;
                            match self.compare(left, right) {
                                Ok(None) => continue,
                                Ok(Some(item)) => Ok(item),
                                Err(e) => Err(e),
                            }
                        }
                    }
                }
            };
            return Some(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::prelude::*;

    use super::ManifestDictDiffItem::*;
    use super::*;
    use crate::Node;
    use crate::revlog::manifest::ManifestFlags;

    const FLAGS: [ManifestFlags; 4] = [
        ManifestFlags::EMPTY,
        ManifestFlags::EXEC,
        ManifestFlags::LINK,
        ManifestFlags::TREE,
    ];

    fn path(path: &[u8]) -> &HgPath {
        HgPath::new(path)
    }

    fn node(hex: &[u8]) -> Node {
        Node::from_hex(hex).unwrap()
    }

    fn node_n(n: u64) -> Node {
        node(format!("{n:040x}").as_bytes())
    }

    /// The path of entry `i` in a manifest from [`Model::new`].
    fn path_n(i: u64) -> Vec<u8> {
        format!("dir{:02}/file{i:03}.txt", i / 10).into_bytes()
    }

    fn new(data: &[u8]) -> ManifestDict {
        ManifestDict::new(NODE_BYTES_LENGTH, data.to_vec()).unwrap()
    }

    fn collect(
        manifest: &ManifestDict,
    ) -> Result<Vec<DecodedManifestEntry<'_>>, RevlogError> {
        manifest.iter().collect()
    }

    fn entry<'a>(
        manifest: &'a ManifestDict,
        path: &[u8],
    ) -> DecodedManifestEntry<'a> {
        manifest.get(HgPath::new(path)).unwrap().unwrap()
    }

    fn diff<'a>(
        m1: &'a ManifestDict,
        m2: &'a ManifestDict,
        clean: bool,
    ) -> Vec<ManifestDictDiffItem<'a>> {
        m1.diff(m2, clean).collect::<Result<_, _>>().unwrap()
    }

    /// The paths that the random tests choose from.
    fn path_pool() -> Vec<Vec<u8>> {
        let mut pool: Vec<Vec<u8>> = vec![
            b"a".to_vec(),
            b"a.txt".to_vec(),
            b"a/b".to_vec(),
            b"a/b/c".to_vec(),
            b"a0".to_vec(),
            b"z".to_vec(),
            vec![b'x'; 300],
        ];
        pool.extend((0..20).map(path_n));
        pool
    }

    /// Creates a manifest from a random subset of `pool`.
    fn random_manifest(
        rng: &mut rand::rngs::StdRng,
        pool: &[Vec<u8>],
    ) -> TestManifest {
        TestManifest::from_model(Model::from_entries(pool.iter().filter_map(
            |p| {
                if !rng.random_bool(0.3) {
                    return None;
                }
                let node = node_n(rng.random_range(0..100));
                let flags = *FLAGS.choose(rng).expect("FLAGS is not empty");
                Some((p.clone(), node, flags))
            },
        )))
    }

    /// Applies one random edit to `manifest`.
    fn random_edit(
        rng: &mut rand::rngs::StdRng,
        pool: &[Vec<u8>],
        manifest: &mut TestManifest,
    ) {
        let p = pool.choose(rng).expect("pool is not empty");
        if rng.random_bool(0.25) {
            manifest.remove(p);
        } else {
            let node = node_n(rng.random_range(0..100));
            let flags = *FLAGS.choose(rng).expect("FLAGS is not empty");
            manifest.set(p, node, flags);
        }
    }

    /// A reference manifest represented as a `BTreeMap`.
    struct Model(BTreeMap<Vec<u8>, (Node, ManifestFlags)>);

    impl Model {
        fn from_entries(
            entries: impl IntoIterator<Item = (Vec<u8>, Node, ManifestFlags)>,
        ) -> Self {
            let entries = entries.into_iter();
            Self(entries.map(|(p, node, flags)| (p, (node, flags))).collect())
        }

        /// Creates a manifest of `count` entries in `count / 10` directories.
        fn new(count: u64) -> Self {
            Self::from_entries(
                (0..count)
                    .map(|i| (path_n(i), node_n(i), FLAGS[(i % 4) as usize])),
            )
        }

        fn len(&self) -> usize {
            self.0.len()
        }

        fn paths(&self) -> Vec<Vec<u8>> {
            self.0.keys().cloned().collect()
        }

        fn text(&self) -> Vec<u8> {
            let mut text = Vec::new();
            for (path, &(node, flags)) in &self.0 {
                text.extend_from_slice(path);
                text.push(b'\0');
                write!(text, "{node:x}").expect("Vec write never fails");
                if let Some(byte) = flags.as_byte() {
                    text.push(byte);
                }
                text.push(b'\n');
            }
            text
        }

        fn entries(&self) -> Vec<DecodedManifestEntry<'_>> {
            self.0
                .iter()
                .map(|(p, &(node, flags))| DecodedManifestEntry {
                    path: path(p),
                    node,
                    flags,
                })
                .collect()
        }

        fn get(&self, p: &[u8]) -> Option<DecodedManifestEntry<'_>> {
            self.0.get_key_value(p).map(|(p, &(node, flags))| {
                DecodedManifestEntry { path: path(p), node, flags }
            })
        }

        /// Returns true if it overwrote an existing path.
        fn set(&mut self, p: &[u8], node: Node, flags: ManifestFlags) -> bool {
            self.0.insert(p.to_vec(), (node, flags)).is_some()
        }

        /// Returns true if the path was found.
        fn remove(&mut self, p: &[u8]) -> bool {
            self.0.remove(p).is_some()
        }

        fn dirs(&self) -> DirsMultiset {
            let paths: Vec<HgPathBuf> =
                self.0.keys().map(|p| HgPathBuf::from_bytes(p)).collect();
            DirsMultiset::from_manifest(&paths)
                .expect("the model's paths have no consecutive slashes")
        }

        /// Returns the differences to `other`, like [`ManifestDict::diff`].
        fn diff<'a>(
            &'a self,
            other: &'a Self,
            clean: bool,
        ) -> Vec<ManifestDictDiffItem<'a>> {
            use ManifestDictDiffItem::*;
            let mut paths: Vec<&Vec<u8>> =
                self.0.keys().chain(other.0.keys()).collect();
            paths.sort();
            paths.dedup();
            paths
                .into_iter()
                .filter_map(|p| match (self.get(p), other.get(p)) {
                    (Some(left), None) => Some(Removed(left)),
                    (None, Some(right)) => Some(Added(right)),
                    (Some(left), Some(right)) if left != right => {
                        Some(Changed(left, right))
                    }
                    (Some(left), Some(_)) => clean.then_some(Clean(left.path)),
                    (None, None) => unreachable!("path is in one of them"),
                })
                .collect()
        }
    }

    /// A [`ManifestDict`] paired with a [`Model`].
    /// Every edit is applied to both and asserts that they match.
    struct TestManifest {
        manifest: ManifestDict,
        model: Model,
    }

    impl TestManifest {
        fn new(count: u64) -> Self {
            Self::from_model(Model::new(count))
        }

        fn from_model(model: Model) -> Self {
            Self { manifest: new(&model.text()), model }
        }

        fn set(&mut self, p: &[u8], node: Node, flags: ManifestFlags) {
            let overwrote = self.manifest.set(path(p), node, flags);
            assert_eq!(overwrote, self.model.set(p, node, flags));
            assert_eq!(self.manifest.len(), self.model.len());
        }

        fn remove(&mut self, p: &[u8]) {
            let found = self.manifest.remove(path(p));
            assert_eq!(found, self.model.remove(p));
            assert_eq!(self.manifest.len(), self.model.len());
        }

        fn paths(&self) -> Vec<Vec<u8>> {
            self.model.paths()
        }

        /// Asserts that `contains` and `get` agree with the model for each of
        /// `paths`, which may include paths that aren't in the manifest.
        fn check_lookups(&self, paths: &[Vec<u8>]) {
            assert_eq!(self.manifest.len(), self.model.len());
            assert_eq!(self.manifest.num_bytes, self.model.text().len());
            for p in paths {
                let expected = self.model.get(p);
                assert_eq!(self.manifest.contains(path(p)), expected.is_some());
                assert_eq!(self.manifest.get(path(p)).unwrap(), expected);
                let flags = expected.map_or(ManifestFlags::EMPTY, |e| e.flags);
                assert_eq!(self.manifest.flags(path(p)), flags);
            }
            // This checks that the incremental updates in `add_to_dirs` and
            // `remove_from_dirs` agree with building the multiset from
            // scratch.
            let dirs = self.manifest.dirs().expect("paths are well formed");
            assert_eq!(*dirs, self.model.dirs());
        }

        /// Asserts that diffing against `other` agrees with the model, in
        /// both directions and both with and without `clean`.
        fn check_diff(&self, other: &Self) {
            for clean in [false, true] {
                assert_eq!(
                    diff(&self.manifest, &other.manifest, clean),
                    self.model.diff(&other.model, clean)
                );
                assert_eq!(
                    diff(&other.manifest, &self.manifest, clean),
                    other.model.diff(&self.model, clean)
                );
            }
        }

        /// Asserts the manifest matches the model before and after compacting,
        /// and that the compacted text parses back to the same entries.
        fn check(&mut self) {
            let Self { manifest, model } = self;
            let expected = model.entries();
            let check_entries = |manifest: &ManifestDict| {
                assert_eq!(manifest.len(), expected.len());
                assert_eq!(manifest.is_empty(), expected.is_empty());
                assert_eq!(collect(manifest).unwrap(), expected);
                for entry in &expected {
                    assert!(manifest.contains(entry.path));
                    assert_eq!(manifest.get(entry.path).unwrap(), Some(*entry));
                }
            };

            check_entries(manifest);
            let text = model.text();
            assert_eq!(manifest.compact(), text);
            check_entries(manifest);
            check_entries(&new(&text));
        }
    }

    /// Test querying an empty manifest.
    #[test]
    fn test_empty() {
        let manifest = new(b"");

        assert!(manifest.is_empty());
        assert_eq!(manifest.len(), 0);

        assert!(!manifest.contains(path(b"")));
        assert!(!manifest.contains(path(b"file.txt")));

        assert_eq!(manifest.get(path(b"")).unwrap(), None);
        assert_eq!(manifest.get(path(b"file.txt")).unwrap(), None);

        assert_eq!(collect(&manifest).unwrap(), &[]);
    }

    /// Test querying a manifest with one entry.
    #[test]
    fn test_one() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let entry = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };

        let manifest = new(text);

        assert!(!manifest.is_empty());
        assert_eq!(manifest.len(), 1);

        assert!(!manifest.contains(path(b"")));
        assert!(manifest.contains(path(b"file.txt")));
        assert!(!manifest.contains(path(b"subdir/other.py")));

        assert_eq!(manifest.get(path(b"")).unwrap(), None);
        assert_eq!(manifest.get(path(b"file.txt")).unwrap(), Some(entry));
        assert_eq!(manifest.get(path(b"subdir/other.py")).unwrap(), None);

        assert_eq!(collect(&manifest).unwrap(), &[entry]);
    }

    /// Test querying a manifest with two entries.
    #[test]
    fn test_two() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            subdir/other.py\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n";
        let entry_1 = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };
        let entry_2 = DecodedManifestEntry {
            path: path(b"subdir/other.py"),
            node: node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            flags: ManifestFlags::EXEC,
        };

        let manifest = new(text);

        assert!(!manifest.is_empty());
        assert_eq!(manifest.len(), 2);

        assert!(!manifest.contains(path(b"")));
        assert!(manifest.contains(path(b"file.txt")));
        assert!(manifest.contains(path(b"subdir/other.py")));

        assert_eq!(manifest.get(path(b"")).unwrap(), None);
        assert_eq!(manifest.get(path(b"file.txt")).unwrap(), Some(entry_1));
        assert_eq!(
            manifest.get(path(b"subdir/other.py")).unwrap(),
            Some(entry_2)
        );

        assert_eq!(collect(&manifest).unwrap(), &[entry_1, entry_2]);
    }

    /// Test parsing invalid manifests.
    #[test]
    fn test_invalid() {
        let text = b"\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::LineTooShort(1)));

        let text = b"\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::EmptyPath));

        let text = b"file.txt 1cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::InvalidLine));

        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::NoTrailingNewline));

        let text =
            b"subdir/other.py\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::NotSorted));

        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            file.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH, text.to_vec());
        assert_eq!(manifest.err(), Some(ManifestError::NotSorted));
    }

    /// Test that `iter_paths` does not stop at a node that is not hex, as it
    /// does not decode nodes, unlike `iter`.
    #[test]
    fn test_iter_paths_bad_node() {
        let text = b"a.txt\x00zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\n\
            b.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let manifest = new(text);
        assert!(manifest.iter().next().unwrap().is_err());
        let paths: Vec<_> = manifest.iter_paths().collect();
        assert_eq!(paths, [path(b"a.txt"), path(b"b.txt")]);
    }

    /// Test parsing a manifest with an unsupported node length.
    #[test]
    fn test_unsupported_node_length() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let manifest = ManifestDict::new(NODE_BYTES_LENGTH + 1, text.to_vec());
        assert_eq!(
            manifest.err(),
            Some(ManifestError::UnsupportedNodeLength(NODE_BYTES_LENGTH + 1))
        );
    }

    /// Test removing a path from an empty manifest.
    #[test]
    fn test_remove_empty() {
        let mut manifest = new(b"");

        assert!(!manifest.remove(path(b"file.txt")));
        assert_eq!(collect(&manifest).unwrap(), &[]);
    }

    /// Test removing a path from a manifest with one entry.
    #[test]
    fn test_remove_one() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        assert!(manifest.remove(path(b"file.txt")));

        assert_eq!(collect(&manifest).unwrap(), &[]);
        assert_eq!(manifest.len(), 0);
        assert!(manifest.is_empty());
        assert!(!manifest.contains(path(b"file.txt")));
        assert!(!manifest.remove(path(b"file.txt")));
    }

    /// Test removing a path from a manifest with two entries.
    #[test]
    fn test_remove_two() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            subdir/other.py\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n";
        let mut manifest = new(text);

        assert!(manifest.remove(path(b"file.txt")));

        let entry_2 = DecodedManifestEntry {
            path: path(b"subdir/other.py"),
            node: node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            flags: ManifestFlags::EXEC,
        };

        assert_eq!(collect(&manifest).unwrap(), &[entry_2]);
        assert_eq!(manifest.len(), 1);
        assert!(!manifest.is_empty());
        assert!(!manifest.contains(path(b"file.txt")));
        assert!(!manifest.remove(path(b"file.txt")));
        assert!(manifest.contains(path(b"subdir/other.py")));

        assert!(manifest.remove(path(b"subdir/other.py")));

        assert_eq!(collect(&manifest).unwrap(), &[]);
        assert_eq!(manifest.len(), 0);
        assert!(manifest.is_empty());
    }

    /// Test setting a path in an empty manifest.
    #[test]
    fn test_set_empty() {
        let mut manifest = new(b"");

        let entry = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };

        let overwrote = manifest.set(entry.path, entry.node, entry.flags);
        assert!(!overwrote);
        assert_eq!(collect(&manifest).unwrap(), &[entry]);
        assert_eq!(manifest.len(), 1);
        assert!(!manifest.is_empty());
        assert!(manifest.contains(entry.path));
        assert_eq!(manifest.get(entry.path).unwrap(), Some(entry));
    }

    /// Test setting a path in a manifest with one entry.
    #[test]
    fn test_set_one() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        let entry_1 = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };
        let entry_2 = DecodedManifestEntry {
            path: path(b"subdir/other.py"),
            node: node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            flags: ManifestFlags::EXEC,
        };

        let overwrote = manifest.set(entry_2.path, entry_2.node, entry_2.flags);
        assert!(!overwrote);
        assert_eq!(collect(&manifest).unwrap(), &[entry_1, entry_2]);
        assert_eq!(manifest.len(), 2);
        assert!(!manifest.is_empty());
        assert!(manifest.contains(entry_1.path));
        assert_eq!(manifest.get(entry_1.path).unwrap(), Some(entry_1));
        assert!(manifest.contains(entry_2.path));
        assert_eq!(manifest.get(entry_2.path).unwrap(), Some(entry_2));
    }

    /// Test setting a path that overwrites an existing manifest entry.
    #[test]
    fn test_set_overwrite() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        let entry = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"cccccccccccccccccccccccccccccccccccccccc"),
            flags: ManifestFlags::LINK,
        };

        let overwrote = manifest.set(entry.path, entry.node, entry.flags);
        assert!(overwrote);
        assert_eq!(collect(&manifest).unwrap(), &[entry]);
        assert_eq!(manifest.get(entry.path).unwrap(), Some(entry));
    }

    /// Test setting a path and then removing it.
    #[test]
    fn test_set_remove() {
        let mut manifest = new(b"");

        let entry = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };

        let overwrote = manifest.set(entry.path, entry.node, entry.flags);
        assert!(!overwrote);
        assert!(manifest.remove(entry.path));
        assert_eq!(collect(&manifest).unwrap(), &[]);
        assert_eq!(manifest.len(), 0);
        assert!(manifest.is_empty());
        assert_eq!(manifest.get(entry.path).unwrap(), None);
    }

    /// Test removing a path and then setting it again.
    #[test]
    fn test_remove_set() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        let entry = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };

        assert!(manifest.remove(entry.path));
        let overwrote = manifest.set(entry.path, entry.node, entry.flags);
        assert!(!overwrote);
        assert_eq!(collect(&manifest).unwrap(), &[entry]);
        assert_eq!(manifest.len(), 1);
        assert!(!manifest.is_empty());
        assert_eq!(manifest.get(entry.path).unwrap(), Some(entry));
    }

    /// Test that setting a node keeps the flags of an existing path.
    #[test]
    fn test_set_node() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5l\n";
        let mut manifest = new(text);

        let new_node = node(b"cccccccccccccccccccccccccccccccccccccccc");

        // Setting the node of an existing path keeps its flags.
        assert!(manifest.set_node(path(b"file.txt"), new_node));
        assert_eq!(
            manifest.get(path(b"file.txt")).unwrap(),
            Some(DecodedManifestEntry {
                path: path(b"file.txt"),
                node: new_node,
                flags: ManifestFlags::LINK,
            })
        );

        // Setting the node of a new path leaves its flags empty.
        assert!(!manifest.set_node(path(b"other.txt"), new_node));
        assert_eq!(
            manifest.get(path(b"other.txt")).unwrap(),
            Some(DecodedManifestEntry {
                path: path(b"other.txt"),
                node: new_node,
                flags: ManifestFlags::EMPTY,
            })
        );
    }

    /// Test that setting flags keeps the node, and does not add paths.
    #[test]
    fn test_set_flags() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        assert!(
            manifest.set_flags(path(b"file.txt"), ManifestFlags::EXEC).unwrap()
        );
        assert_eq!(
            manifest.get(path(b"file.txt")).unwrap(),
            Some(DecodedManifestEntry {
                path: path(b"file.txt"),
                node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
                flags: ManifestFlags::EXEC,
            })
        );

        assert!(
            !manifest
                .set_flags(path(b"other.txt"), ManifestFlags::EXEC)
                .unwrap()
        );
        assert!(!manifest.contains(path(b"other.txt")));
    }

    /// Test that a path with consecutive slashes, which `set` accepts, makes
    /// computing the directories fail.
    #[test]
    fn test_dirs_with_consecutive_slashes() {
        let mut manifest = new(b"");
        manifest.set(path(b"a//b"), node_n(1), ManifestFlags::EMPTY);
        assert!(manifest.has_dir(path(b"a")).is_err());
    }

    /// Test basic cases of compacting the manifest text.
    #[test]
    fn test_compact() {
        let text = b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n";
        let mut manifest = new(text);

        assert_eq!(manifest.compact(), text);

        let entry_1 = DecodedManifestEntry {
            path: path(b"file.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };
        let entry_1_changed =
            DecodedManifestEntry { flags: ManifestFlags::LINK, ..entry_1 };
        let entry_2 = DecodedManifestEntry {
            path: path(b"subdir/other.py"),
            node: node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            flags: ManifestFlags::EXEC,
        };

        let overwrote =
            manifest.set(entry_1.path, entry_1.node, entry_1_changed.flags);
        assert!(overwrote);
        assert_eq!(
            manifest.compact(),
            b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5l\n"
        );

        let overwrote = manifest.set(entry_2.path, entry_2.node, entry_2.flags);
        assert!(!overwrote);
        assert_eq!(
            manifest.compact(),
            b"file.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5l\n\
            subdir/other.py\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n"
        );
        assert_eq!(manifest.len(), 2);
        assert!(manifest.contains(entry_1.path));
        assert!(manifest.contains(entry_2.path));
        assert_eq!(manifest.get(entry_1.path).unwrap(), Some(entry_1_changed));
        assert_eq!(manifest.get(entry_2.path).unwrap(), Some(entry_2));
        assert_eq!(collect(&manifest).unwrap(), &[entry_1_changed, entry_2]);

        assert!(manifest.remove(entry_1.path));
        assert_eq!(
            manifest.compact(),
            b"subdir/other.py\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n"
        );
        assert_eq!(manifest.len(), 1);
        assert!(!manifest.contains(entry_1.path));
        assert!(manifest.contains(entry_2.path));
        assert_eq!(manifest.get(entry_1.path).unwrap(), None);
        assert_eq!(manifest.get(entry_2.path).unwrap(), Some(entry_2));
        assert_eq!(collect(&manifest).unwrap(), &[entry_2]);
    }

    /// Test compacting a manifest when it starts out empty, after adding
    /// entries, and again after removing the entries.
    #[test]
    fn test_compact_from_empty() {
        let mut manifest = new(b"");

        assert_eq!(manifest.compact(), b"");

        manifest.set(
            path(b"b.txt"),
            node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            ManifestFlags::EXEC,
        );
        manifest.set(
            path(b"a.txt"),
            node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            ManifestFlags::EMPTY,
        );

        let expected = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            b.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n";
        assert_eq!(manifest.compact(), expected);
        assert_eq!(manifest.len(), 2);
        assert_eq!(
            collect(&manifest).unwrap(),
            collect(&new(expected)).unwrap()
        );

        assert!(manifest.remove(path(b"a.txt")));
        assert!(manifest.remove(path(b"b.txt")));

        assert_eq!(manifest.compact(), b"");
        assert_eq!(manifest.len(), 0);
        assert!(manifest.is_empty());
        assert_eq!(collect(&manifest).unwrap(), &[]);
    }

    /// Test various edge cases of compacting.
    #[test]
    fn test_compact_edge_cases() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n";
        let mut manifest = new(text);

        // An insert before the first line, an insert between two lines, an
        // overwrite, a removal, and an insert after the last line.
        manifest.set(
            path(b"0.txt"),
            node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            ManifestFlags::EMPTY,
        );
        manifest.set(
            path(b"b.txt"),
            node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            ManifestFlags::EMPTY,
        );
        assert!(manifest.set(
            path(b"c.txt"),
            node(b"57b886b07d3f850247a6d7ebf514b60d080f6041"),
            ManifestFlags::EXEC
        ));
        assert!(manifest.remove(path(b"e.txt")));
        manifest.set(
            path(b"f.txt"),
            node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            ManifestFlags::LINK,
        );

        let expected = b"0.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            b.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47\n\
            c.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041x\n\
            f.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5l\n";
        assert_eq!(manifest.compact(), expected);
        assert_eq!(
            collect(&manifest).unwrap(),
            collect(&new(expected)).unwrap()
        );
    }

    /// Test compacting when there are runs of consecutive updates and removals.
    #[test]
    fn test_compact_runs_of_lines() {
        let mut manifest = TestManifest::new(100);

        // A run of adjacent updates.
        for i in 10..15 {
            manifest.set(&path_n(i), node_n(900 + i), ManifestFlags::TREE);
        }
        // A run of adjacent removals.
        for i in 30..40 {
            manifest.remove(&path_n(i));
        }
        // An update immediately after the removals.
        manifest.set(&path_n(40), node_n(940), ManifestFlags::EXEC);

        manifest.check();
    }

    /// Test compacting when there are runs of consecutive inserts.
    #[test]
    fn test_compact_consecutive_inserts() {
        let mut manifest = TestManifest::new(20);

        // Several inserts before the first line.
        for i in 0..5u64 {
            let p = format!("aaa{i}.txt").into_bytes();
            manifest.set(&p, node_n(i), ManifestFlags::EMPTY);
        }
        // Several inserts between two existing lines.
        for i in 0..5u64 {
            let letter = char::from(b'a' + i as u8);
            let p = format!("dir00/file000{letter}.txt").into_bytes();
            manifest.set(&p, node_n(i), ManifestFlags::LINK);
        }
        // An update right after the inserts.
        manifest.set(&path_n(1), node_n(901), ManifestFlags::TREE);
        // Several inserts after the last line.
        for i in 0..5u64 {
            let p = format!("zzz{i}.txt").into_bytes();
            manifest.set(&p, node_n(i), ManifestFlags::EXEC);
        }

        manifest.check();
    }

    /// Test compacting after removing every path in the manifest.
    #[test]
    fn test_compact_remove_all() {
        let mut manifest = TestManifest::new(50);
        for p in manifest.paths() {
            manifest.remove(&p);
        }
        manifest.check();
    }

    /// Test compacting repeatedly after multiple rounds of changes.
    #[test]
    fn test_compact_repeatedly() {
        let mut manifest = TestManifest::new(50);

        for round in 0..5u64 {
            for i in 0..3u64 {
                let inserted = format!("new{round}{i}.txt").into_bytes();
                manifest.set(&inserted, node_n(i), ManifestFlags::TREE);
                let updated = path_n(i * 10 + round);
                manifest.set(
                    &updated,
                    node_n(900 + round),
                    ManifestFlags::EXEC,
                );
            }
            manifest.remove(&path_n(round * 10 + 9));

            manifest.check();
        }
    }

    /// Test diffing a manifest with itself (should be all clean).
    #[test]
    fn test_diff_self() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n";
        let m = new(text);

        assert_eq!(diff(&m, &m, false), &[]);
        assert_eq!(
            diff(&m, &m, true),
            &[
                Clean(path(b"a.txt")),
                Clean(path(b"c.txt")),
                Clean(path(b"e.txt")),
            ]
        );
    }

    /// Test that `diff` compares nodes as they are written, like the C
    /// implementation: the same node in another case is a change, and a node
    /// that is not hex is only an error in an entry that is yielded.
    #[test]
    fn test_diff_raw() {
        let lower = new(b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n");
        let upper = new(b"a.txt\x001CBA44D2EE7E7F148329F51923E71A319168E2E5\n");
        let entry = DecodedManifestEntry {
            path: path(b"a.txt"),
            node: node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            flags: ManifestFlags::EMPTY,
        };
        assert_eq!(diff(&lower, &upper, false), &[Changed(entry, entry)]);

        let bad = new(b"a.txt\x00zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\n");
        assert_eq!(diff(&bad, &bad, true), &[Clean(path(b"a.txt"))]);
    }

    /// Test diffing an empty manifest to/from a nonempty manifest.
    #[test]
    fn test_diff_empty() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n";
        let m = new(text);
        let empty = new(b"");

        assert_eq!(
            diff(&m, &empty, false),
            &[
                Removed(entry(&m, b"a.txt")),
                Removed(entry(&m, b"c.txt")),
                Removed(entry(&m, b"e.txt")),
            ]
        );
        assert_eq!(
            diff(&empty, &m, false),
            &[
                Added(entry(&m, b"a.txt")),
                Added(entry(&m, b"c.txt")),
                Added(entry(&m, b"e.txt")),
            ]
        );
        assert_eq!(diff(&empty, &empty, false), &[]);
        assert_eq!(diff(&empty, &empty, true), &[]);
    }

    /// Test diffing two different nonempty manifests.
    #[test]
    fn test_diff_different() {
        let text_1 = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n";
        let text_2 = b"b.txt\x00cccccccccccccccccccccccccccccccccccccccc\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041\n";
        let m1 = new(text_1);
        let m2 = new(text_2);

        assert_eq!(
            diff(&m1, &m2, false),
            &[
                Removed(entry(&m1, b"a.txt")),
                Added(entry(&m2, b"b.txt")),
                Changed(entry(&m1, b"e.txt"), entry(&m2, b"e.txt")),
            ]
        );
        assert_eq!(
            diff(&m1, &m2, true),
            &[
                Removed(entry(&m1, b"a.txt")),
                Added(entry(&m2, b"b.txt")),
                Clean(path(b"c.txt")),
                Changed(entry(&m1, b"e.txt"), entry(&m2, b"e.txt")),
            ]
        );
    }

    /// Test diffing a manifest with in-memory edits against its base text.
    #[test]
    fn test_diff_with_edits() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n";
        let m1 = new(text);
        let mut m2 = new(text);
        assert!(m2.remove(path(b"a.txt")));
        m2.set(
            path(b"b.txt"),
            node(b"cccccccccccccccccccccccccccccccccccccccc"),
            ManifestFlags::EMPTY,
        );
        assert!(m2.set(
            path(b"c.txt"),
            node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            ManifestFlags::LINK
        ));

        assert_eq!(
            diff(&m1, &m2, false),
            &[
                Removed(entry(&m1, b"a.txt")),
                Added(entry(&m2, b"b.txt")),
                Changed(entry(&m1, b"c.txt"), entry(&m2, b"c.txt")),
            ]
        );
    }

    /// Test filtering some/all paths out of a manifest.
    #[test]
    fn test_filter() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n";
        let manifest = new(text);

        let keep_all = |_: &HgPath| Ok::<_, ()>(true);
        let mut filtered = manifest.filter(keep_all).unwrap();
        assert_eq!(filtered.len(), 3);
        assert_eq!(filtered.compact(), text);

        let mut filtered =
            manifest.filter(|p| Ok::<_, ()>(p != path(b"c.txt"))).unwrap();
        assert_eq!(filtered.len(), 2);
        assert_eq!(
            filtered.compact(),
            b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            e.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n"
        );

        let mut filtered = manifest.filter(|_| Ok::<_, ()>(false)).unwrap();
        assert!(filtered.is_empty());
        assert_eq!(filtered.compact(), b"");

        assert_eq!(
            manifest.filter(|_| Err::<bool, _>("nope")).err(),
            Some("nope")
        );
    }

    /// Test filtering a manifest that has in-memory edits.
    #[test]
    fn test_filter_with_edits() {
        let text = b"a.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n";
        let mut manifest = new(text);
        assert!(manifest.remove(path(b"a.txt")));
        manifest.set(
            path(b"b.txt"),
            node(b"cccccccccccccccccccccccccccccccccccccccc"),
            ManifestFlags::LINK,
        );
        assert!(manifest.set(
            path(b"c.txt"),
            node(b"e14fa8304bb04039a7e7e7ffa170715fa2136e47"),
            ManifestFlags::EMPTY
        ));

        // Keeps an in-memory insert and an in-memory update.
        let mut filtered = manifest.filter(|_| Ok::<_, ()>(true)).unwrap();
        assert_eq!(
            filtered.compact(),
            b"b.txt\x00ccccccccccccccccccccccccccccccccccccccccl\n\
            c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47\n"
        );

        let mut filtered =
            manifest.filter(|p| Ok::<_, ()>(p == path(b"b.txt"))).unwrap();
        assert_eq!(
            filtered.compact(),
            b"b.txt\x00ccccccccccccccccccccccccccccccccccccccccl\n"
        );
    }

    /// The three-entry manifest that the tests of matching and of
    /// `files_not_in` use.
    fn three_file_manifest() -> ManifestDict {
        new(b"a/b.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n\
            a/c.txt\x00e14fa8304bb04039a7e7e7ffa170715fa2136e47x\n\
            d.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n")
    }

    /// Returns `paths` as byte strings, for comparing to literals.
    fn paths(paths: &[HgPathBuf]) -> Vec<&[u8]> {
        paths.iter().map(|p| p.as_bytes()).collect()
    }

    #[test]
    fn test_files_not_in() {
        let m1 = three_file_manifest();
        let mut m2 = three_file_manifest();
        assert!(m2.remove(path(b"a/c.txt")));
        m2.set(
            path(b"e.txt"),
            node(b"1cba44d2ee7e7f148329f51923e71a319168e2e5"),
            ManifestFlags::EMPTY,
        );

        assert_eq!(paths(&m1.files_not_in(&m2)), [b"a/c.txt".as_slice()]);
        assert_eq!(paths(&m2.files_not_in(&m1)), [b"e.txt".as_slice()]);
    }

    /// A matcher for tests, standing in for a Python matcher.
    struct TestMatcher {
        exact: bool,
        prefix: bool,
        files: Vec<HgPathBuf>,
        predicate: fn(&HgPath) -> bool,
    }

    impl TestMatcher {
        /// A matcher that matches `files` and nothing else.
        fn exact(files: &[&[u8]]) -> Self {
            Self {
                exact: true,
                prefix: false,
                files: to_paths(files),
                predicate: |_| unreachable!("exact matchers use the fast path"),
            }
        }

        /// A matcher that names `files` but matches by `predicate`.
        fn pattern(files: &[&[u8]], predicate: fn(&HgPath) -> bool) -> Self {
            Self {
                exact: false,
                prefix: false,
                files: to_paths(files),
                predicate,
            }
        }
    }

    impl ManifestMatcher for TestMatcher {
        type Error = RevlogError;

        fn always(&self) -> Result<bool, RevlogError> {
            Ok(false)
        }

        fn is_exact(&self) -> Result<bool, RevlogError> {
            Ok(self.exact)
        }

        fn is_prefix(&self) -> Result<bool, RevlogError> {
            Ok(self.prefix)
        }

        fn files(&self) -> Result<Vec<HgPathBuf>, RevlogError> {
            Ok(self.files.clone())
        }

        fn matches(&self, path: &HgPath) -> Result<bool, RevlogError> {
            Ok((self.predicate)(path))
        }
    }

    /// Returns `paths` as [`HgPathBuf`]s.
    fn to_paths(paths: &[&[u8]]) -> Vec<HgPathBuf> {
        paths.iter().map(|p| HgPathBuf::from_bytes(p)).collect()
    }

    #[test]
    fn test_matching() {
        let manifest = three_file_manifest();
        let matching = |matcher: &TestMatcher| {
            let mut matching = manifest.matching(matcher).unwrap();
            matching.compact().to_vec()
        };

        // An exact matcher looks up the paths it names, and skips the ones
        // that are not in the manifest.
        let exact = TestMatcher::exact(&[b"d.txt", b"gone.txt"]);
        assert_eq!(
            matching(&exact),
            b"d.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n"
        );

        // A prefix matcher only does so if the manifest has all of them, so
        // here it is asked about every path instead.
        let mut prefix =
            TestMatcher::pattern(&[b"a/b.txt", b"gone.txt"], |p| {
                p == path(b"d.txt")
            });
        prefix.prefix = true;
        assert_eq!(
            matching(&prefix),
            b"d.txt\x0057b886b07d3f850247a6d7ebf514b60d080f6041l\n"
        );
        prefix.files = to_paths(&[b"a/b.txt"]);
        assert_eq!(
            matching(&prefix),
            b"a/b.txt\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n"
        );
    }

    #[test]
    fn test_walk() {
        let manifest = three_file_manifest();

        // An exact matcher yields the paths it names that the manifest has,
        // and reports none as unseen, like manifestdict.
        let exact = TestMatcher::exact(&[b"d.txt", b"gone.txt"]);
        let Walk::Paths { matched, unseen } = manifest.walk(&exact).unwrap()
        else {
            panic!("exact matchers look up the paths they name");
        };
        assert_eq!(paths(&matched), [b"d.txt".as_slice()]);
        assert!(unseen.is_empty());

        // Other matchers are asked about every path, and the paths they name
        // may be unseen, except the empty one.
        let pattern = TestMatcher::pattern(&[b"a", b"gone.txt", b""], |p| {
            p.as_bytes() != b"a/c.txt"
        });
        let Walk::Paths { matched, unseen } = manifest.walk(&pattern).unwrap()
        else {
            panic!("pattern matchers match some paths");
        };
        assert_eq!(paths(&matched), [b"a/b.txt".as_slice(), b"d.txt"]);
        assert_eq!(paths(&unseen), [b"a".as_slice(), b"gone.txt"]);
    }

    /// Test that paths in the manifest are kept in the correct order,
    /// especially when there is a mix of on-disk and in-memory entries.
    #[test]
    fn test_path_ordering() {
        let names: [&[u8]; 6] =
            [b"a", b"a.txt", b"a/b", b"a/b/c", b"a0", b"ab"];
        let model = Model::from_entries(
            names
                .iter()
                .enumerate()
                .map(|(i, &p)| (p.to_vec(), node_n(i as u64), FLAGS[i % 4])),
        );
        let mut manifest = TestManifest::from_model(model);

        manifest.check();

        // Add new paths by prefixing and suffixing each existing one.
        for (i, name) in names.iter().enumerate() {
            let mut p = name.to_vec();
            p.insert(0, b'.');
            manifest.set(&p, node_n(100 + i as u64), ManifestFlags::EXEC);
            let mut p = name.to_vec();
            p.push(b'.');
            manifest.set(&p, node_n(200 + i as u64), ManifestFlags::EXEC);
        }

        manifest.check();
    }

    /// Test that the longest paths fit, whatever the flags, and that longer
    /// ones are refused.
    #[test]
    fn test_max_path_length() {
        let text = |path_len: usize| {
            let mut text = vec![b'a'; path_len];
            text.extend_from_slice(
                b"\x001cba44d2ee7e7f148329f51923e71a319168e2e5\n",
            );
            text
        };

        let mut manifest =
            ManifestDict::new(NODE_BYTES_LENGTH, text(MAX_PATH_LENGTH))
                .unwrap();
        let longest = vec![b'a'; MAX_PATH_LENGTH];
        manifest.set(path(&longest), node_n(1), ManifestFlags::EXEC);
        let mut expected = longest.clone();
        expected.extend_from_slice(format!("\0{:x}x\n", node_n(1)).as_bytes());
        assert_eq!(manifest.compact(), expected);

        let manifest =
            ManifestDict::new(NODE_BYTES_LENGTH, text(MAX_PATH_LENGTH + 1));
        assert_eq!(
            manifest.err(),
            Some(ManifestError::PathTooLong(MAX_PATH_LENGTH + 1))
        );
    }

    /// Test that manifests with long paths work.
    #[test]
    fn test_long_paths() {
        let lengths = [1usize, 2, 200, 1000, 5000];
        let model = Model::from_entries(lengths.into_iter().enumerate().map(
            |(i, len)| {
                (vec![b'a' + i as u8; len], node_n(i as u64), FLAGS[i % 4])
            },
        ));
        let mut manifest = TestManifest::from_model(model);

        manifest.check();
        manifest.set(&[b'z'; 2000], node_n(99), ManifestFlags::LINK);
        manifest.remove(&[b'c'; 200]);
        manifest.check();
    }

    /// Test consistency with the model after performing random operations.
    #[test]
    fn test_random_operations() {
        let pool = path_pool();
        for seed in 0..64 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let mut manifest = random_manifest(&mut rng, &pool);

            for _ in 0..30 {
                random_edit(&mut rng, &pool, &mut manifest);
                manifest.check_lookups(&pool);

                // Compact from a partially edited state, then keep editing.
                if rng.random_bool(0.2) {
                    manifest.check();
                }
            }

            manifest.check();
        }
    }

    /// Test diffing manifests after performing random operations on both.
    #[test]
    fn test_random_diff() {
        let pool = path_pool();
        for seed in 0..64 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let mut m1 = random_manifest(&mut rng, &pool);
            let mut m2 = random_manifest(&mut rng, &pool);
            m1.check_diff(&m1);
            m1.check_diff(&m2);

            // Diff with pending edits on one or both sides.
            for _ in 0..10 {
                random_edit(&mut rng, &pool, &mut m1);
                m1.check_diff(&m2);
                random_edit(&mut rng, &pool, &mut m2);
                m1.check_diff(&m2);
            }

            // Compacting one side must not change the diff.
            m1.manifest.compact();
            m1.check_diff(&m2);
        }
    }
}
