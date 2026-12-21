//! The "version 2" disk representation of the dirstate
//!
//! See `mercurial/helptext/internals/dirstate-v2.txt`

use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;
use std::path::Path;

use bitflags::bitflags;
use bytes_cast::BytesCast;
use bytes_cast::unaligned::U16Be;
use bytes_cast::unaligned::U32Be;
use format_bytes::format_bytes;
use format_bytes::write_bytes;
use rand::RngExt;
use uuid::Uuid;

use super::DirstateError;
use super::dirstate_map::DirstateIdentity;
use crate::DirstateParents;
use crate::dirstate::dirstate_map::DirstateMap;
use crate::dirstate::dirstate_map::DirstateMapWriteMode;
use crate::dirstate::dirstate_map::DirstateVersion;
use crate::dirstate::dirstate_map::NodeRef;
use crate::dirstate::dirstate_map::{self};
use crate::dirstate::entry::DirstateEntry;
use crate::dirstate::entry::DirstateV2Data;
use crate::dirstate::entry::TruncatedTimestamp;
use crate::dirstate::on_disk;
use crate::dirstate::path_with_basename::WithBasename;
use crate::errors::HgBacktrace;
use crate::errors::HgError;
use crate::errors::IoResultExt;
use crate::repo::Repo;
use crate::requirements::DIRSTATE_TRACKED_HINT_V1;
use crate::revlog::manifest::ManifestFlags;
use crate::segmented_bytes::Error as SegmentedBytesError;
use crate::segmented_bytes::SegmentedBytesSlice;
use crate::utils::docket::DocketError;
use crate::utils::docket::DocketErrorKind;
use crate::utils::hg_path::HgPath;
use crate::utils::u_u32;
use crate::utils::u_u64;
use crate::utils::u32_u;
use crate::vfs::Vfs;

/// Added at the start of `.hg/dirstate` when the "v2" format is used.
/// This a redundant sanity check more than an actual "magic number" since
/// `.hg/requires` already governs which format should be used.
pub const V2_FORMAT_MARKER: &[u8; 12] = b"dirstate-v2\n";

/// Keep space for 256-bit hashes
const STORED_NODE_ID_BYTES: usize = 32;

/// … even though only 160 bits are used for now, with SHA-1
const USED_NODE_ID_BYTES: usize = 20;

pub(super) const IGNORE_PATTERNS_HASH_LEN: usize = 20;
pub(super) type IgnorePatternsHash = [u8; IGNORE_PATTERNS_HASH_LEN];

/// Must match constants of the same names in `mercurial/dirstateutils/v2.py`
const TREE_METADATA_SIZE: usize = 44;
const NODE_SIZE: usize = 44;

/// Make sure that size-affecting changes are made knowingly
#[allow(unused)]
fn static_assert_size_of() {
    let _ = std::mem::transmute::<TreeMetadata, [u8; TREE_METADATA_SIZE]>;
    let _ = std::mem::transmute::<DocketHeader, [u8; TREE_METADATA_SIZE + 81]>;
    let _ = std::mem::transmute::<Node, [u8; NODE_SIZE]>;
}

// Must match `HEADER` in `mercurial/dirstateutils/docket.py`
#[derive(BytesCast)]
#[repr(C)]
struct DocketHeader {
    marker: [u8; V2_FORMAT_MARKER.len()],
    parent_1: [u8; STORED_NODE_ID_BYTES],
    parent_2: [u8; STORED_NODE_ID_BYTES],

    metadata: TreeMetadata,

    /// Counted in bytes
    data_size: Size,

    uuid_size: u8,
}

pub struct Docket<'on_disk> {
    header: &'on_disk DocketHeader,
    pub uuid: &'on_disk [u8],
}

/// Fields are documented in the *Tree metadata in the docket file*
/// section of `mercurial/helptext/internals/dirstate-v2.txt`
#[derive(BytesCast, Copy, Clone)]
#[repr(C)]
pub struct TreeMetadata {
    root_nodes: ChildNodes,
    nodes_with_entry_count: Size,
    nodes_with_copy_source_count: Size,
    unreachable_bytes: Size,
    unused: [u8; 4],

    /// See *Optional hash of ignore patterns* section of
    /// `mercurial/helptext/internals/dirstate-v2.txt`
    ignore_patterns_hash: IgnorePatternsHash,
}

/// Fields are documented in the *The data file format*
/// section of `mercurial/helptext/internals/dirstate-v2.txt`
#[derive(BytesCast, Debug)]
#[repr(C)]
pub(super) struct Node {
    full_path: PathSlice,

    /// In bytes from `self.full_path.start`
    base_name_start: PathSize,

    copy_source: OptPathSlice,
    children: ChildNodes,
    pub(super) descendants_with_entry_count: Size,
    pub(super) tracked_descendants_count: Size,
    flags: U16Be,
    size: U32Be,
    mtime: PackedTruncatedTimestamp,
}

bitflags! {
    #[repr(C)]
    struct Flags: u16 {
        const WDIR_TRACKED = 1 << 0;
        const P1_TRACKED = 1 << 1;
        const P2_INFO = 1 << 2;
        const MODE_EXEC_PERM = 1 << 3;
        const MODE_IS_SYMLINK = 1 << 4;
        const HAS_FALLBACK_EXEC = 1 <<  5;
        const FALLBACK_EXEC = 1 <<  6;
        const HAS_FALLBACK_SYMLINK = 1 <<  7;
        const FALLBACK_SYMLINK = 1 <<  8;
        const EXPECTED_STATE_IS_MODIFIED = 1 << 9;
        const HAS_MODE_AND_SIZE = 1 <<10;
        const HAS_MTIME = 1 <<11;
        const MTIME_SECOND_AMBIGUOUS = 1 << 12;
        const DIRECTORY = 1 <<13;
        const ALL_UNKNOWN_RECORDED = 1 <<14;
        const ALL_IGNORED_RECORDED = 1 <<15;
    }
}

/// Duration since the Unix epoch
#[derive(BytesCast, Copy, Clone, Debug)]
#[repr(C)]
struct PackedTruncatedTimestamp {
    truncated_seconds: U32Be,
    nanoseconds: U32Be,
}

/// Counted in bytes from the start of the file
///
/// NOTE: not supporting `.hg/dirstate` files larger than 4 GiB.
type Offset = U32Be;

/// Counted in number of items
///
/// NOTE: we choose not to support counting more than 4 billion nodes anywhere.
type Size = U32Be;

/// Counted in bytes
///
/// NOTE: we choose not to support file names/paths longer than 64 KiB.
type PathSize = U16Be;

/// A contiguous sequence of `len` times `Node`, representing the child nodes
/// of either some other node or of the repository root.
///
/// Always sorted by ascending `full_path`, to allow binary search.
/// Since nodes with the same parent nodes also have the same parent path,
/// only the `base_name`s need to be compared during binary search.
#[derive(BytesCast, Copy, Clone, Debug)]
#[repr(C)]
struct ChildNodes {
    start: Offset,
    len: Size,
}

/// A `HgPath` of `len` bytes
#[derive(BytesCast, Copy, Clone, Debug)]
#[repr(C)]
struct PathSlice {
    start: Offset,
    len: PathSize,
}

/// Either nothing if `start == 0`, or a `HgPath` of `len` bytes
type OptPathSlice = PathSlice;

/// Unexpected file format found in `.hg/dirstate` with the "v2" format.
///
/// This should only happen if Mercurial is buggy or a repository is corrupted.
#[derive(Debug, PartialEq)]
pub enum DirstateV2ParseError {
    /// The tree is somehow corrupted
    CorruptedTreeMetadata {
        expected_len: usize,
        got: usize,
        backtrace: HgBacktrace,
    },
    /// Not enough bytes to parse whatever needs to be parse
    NotEnoughBytes { start: usize, len: usize, backtrace: HgBacktrace },
    /// This slice is invalid and cannot be parsed
    InvalidSlice {
        /// `None` if the expected length overflows
        expected_len: Option<usize>,
        got: usize,
        backtrace: HgBacktrace,
    },
    /// This timestamp cannot be represented in the dirstate
    TimestampNotInRange {
        truncated_seconds: u32,
        nanoseconds: u32,
        backtrace: HgBacktrace,
    },
    /// The backing [`SegmentedBytes`] has returned an error
    SegmentedBytes(SegmentedBytesError),
}

impl TreeMetadata {
    pub fn as_bytes(&self) -> &[u8] {
        BytesCast::as_bytes(self)
    }
}

impl Docket<'_> {
    /// Generate the identifier for a new data file
    ///
    /// TODO: support the `HGTEST_UUIDFILE` environment variable.
    /// See `mercurial/revlogutils/docket.py`
    pub fn new_uid() -> String {
        const ID_LENGTH: usize = 8;
        let mut id = String::with_capacity(ID_LENGTH);
        let mut rng = rand::rng();
        for _ in 0..ID_LENGTH {
            // One random hexadecimal digit.
            // `unwrap` never panics because `impl Write for String`
            // never returns an error.
            write!(&mut id, "{:x}", rng.random_range(0..16)).unwrap();
        }
        id
    }

    pub fn serialize(
        parents: DirstateParents,
        tree_metadata: TreeMetadata,
        data_size: u64,
        uuid: &[u8],
    ) -> Result<Vec<u8>, std::num::TryFromIntError> {
        let header = DocketHeader {
            marker: *V2_FORMAT_MARKER,
            parent_1: parents.p1.pad_to_256_bits(),
            parent_2: parents.p2.pad_to_256_bits(),
            metadata: tree_metadata,
            data_size: u32::try_from(data_size)?.into(),
            uuid_size: uuid.len().try_into()?,
        };
        let header = header.as_bytes();
        let mut docket = Vec::with_capacity(header.len() + uuid.len());
        docket.extend_from_slice(header);
        docket.extend_from_slice(uuid);
        Ok(docket)
    }

    pub fn parents(&self) -> DirstateParents {
        use crate::Node;
        let p1 = Node::try_from(&self.header.parent_1[..USED_NODE_ID_BYTES])
            .unwrap();
        let p2 = Node::try_from(&self.header.parent_2[..USED_NODE_ID_BYTES])
            .unwrap();
        DirstateParents { p1, p2 }
    }

    pub fn tree_metadata(&self) -> &[u8] {
        self.header.metadata.as_bytes()
    }

    pub fn data_size(&self) -> usize {
        // This `unwrap` could only panic on a 16-bit CPU
        self.header.data_size.get().try_into().unwrap()
    }

    pub fn data_filename(&self) -> String {
        String::from_utf8(format_bytes!(b"dirstate.{}", self.uuid))
            .expect("the uuid is checked to be ASCII by `read_docket`")
    }
}

pub fn read_docket(on_disk: &[u8]) -> Result<Docket<'_>, HgError> {
    let (header, uuid) = DocketHeader::from_bytes(on_disk).map_err(|_| {
        DocketError::new("dirstate", DocketErrorKind::Corrupted)
    })?;
    if !uuid.iter().all(u8::is_ascii_alphanumeric) {
        // The uuid names the data file, which must stay inside `.hg`
        return Err(
            DocketError::new("dirstate", DocketErrorKind::Corrupted).into()
        );
    }
    if header.marker != *V2_FORMAT_MARKER {
        return Err(DocketError::new(
            "dirstate",
            DocketErrorKind::BadFormatMarker,
        )
        .into());
    }
    if uuid.len() != header.uuid_size as usize {
        return Err(
            DocketError::new("dirstate", DocketErrorKind::Corrupted).into()
        );
    }
    Ok(Docket { header, uuid })
}

pub(super) fn read<'on_disk>(
    on_disk: SegmentedBytesSlice<'on_disk>,
    metadata: &[u8],
    uuid: Vec<u8>,
    identity: Option<DirstateIdentity>,
) -> Result<DirstateMap<'on_disk>, DirstateV2ParseError> {
    if on_disk.is_empty() {
        let mut map = DirstateMap::empty();
        map.identity = identity;
        map.old_uuid = Some(uuid);
        map.dirstate_version = DirstateVersion::V2;
        return Ok(map);
    }
    let (meta, _) = TreeMetadata::from_bytes(metadata).map_err(|_| {
        DirstateV2ParseError::CorruptedTreeMetadata {
            expected_len: std::mem::size_of::<TreeMetadata>(),
            got: metadata.len(),
            backtrace: HgBacktrace::capture(),
        }
    })?;
    let dirstate_map = DirstateMap {
        on_disk,
        root: dirstate_map::ChildNodes::OnDisk(read_nodes(
            on_disk,
            meta.root_nodes,
        )?),
        nodes_with_entry_count: meta.nodes_with_entry_count.get(),
        nodes_with_copy_source_count: meta.nodes_with_copy_source_count.get(),
        ignore_patterns_hash: meta.ignore_patterns_hash,
        unreachable_bytes: meta.unreachable_bytes.get(),
        old_data_size: on_disk.len(),
        old_uuid: Some(uuid),
        identity,
        dirstate_version: DirstateVersion::V2,
        write_mode: DirstateMapWriteMode::Auto,
        use_tracked_hint: false,
    };
    Ok(dirstate_map)
}

impl Node {
    pub(super) fn full_path<'on_disk>(
        &self,
        on_disk: impl AppendOnlyRead<'on_disk>,
    ) -> Result<&'on_disk HgPath, DirstateV2ParseError> {
        read_hg_path(on_disk, self.full_path)
    }

    /// Return the full path of this node inside the appended part of an
    /// incremental rewrite, given the `offset` of the previous on-disk
    /// serialization. Useful when post-processing nodes.
    fn full_path_appended<'on_disk>(
        &self,
        appended_part: &'on_disk [u8],
        offset: u32,
    ) -> Result<&'on_disk HgPath, DirstateV2ParseError> {
        let start = self.full_path.start.get();
        let start =
            start.checked_sub(offset).expect("offset must be lower than start");
        let slice = PathSlice { start: start.into(), len: self.full_path.len };
        read_hg_path(appended_part, slice)
    }

    pub(super) fn base_name_start(
        &self,
    ) -> Result<usize, DirstateV2ParseError> {
        let start = self.base_name_start.get();
        let len = self.full_path.len.get();
        if start < len {
            let start = usize::from(start);
            Ok(start)
        } else {
            Err(DirstateV2ParseError::NotEnoughBytes {
                start: start.into(),
                len: len.into(),
                backtrace: HgBacktrace::capture(),
            })
        }
    }

    pub(super) fn base_name<'on_disk>(
        &self,
        on_disk: SegmentedBytesSlice<'on_disk>,
    ) -> Result<&'on_disk HgPath, DirstateV2ParseError> {
        let full_path = self.full_path(on_disk)?;
        let base_name_start = self.base_name_start()?;
        Ok(HgPath::new(&full_path.as_bytes()[base_name_start..]))
    }

    pub(super) fn path<'on_disk>(
        &self,
        on_disk: SegmentedBytesSlice<'on_disk>,
    ) -> Result<dirstate_map::NodeKey<'on_disk>, DirstateV2ParseError> {
        Ok(WithBasename::from_raw_parts(
            Cow::Borrowed(self.full_path(on_disk)?),
            self.base_name_start()?,
        ))
    }

    pub(super) fn has_copy_source(&self) -> bool {
        self.copy_source.start.get() != 0
    }

    pub(super) fn copy_source<'on_disk>(
        &self,
        on_disk: SegmentedBytesSlice<'on_disk>,
    ) -> Result<Option<&'on_disk HgPath>, DirstateV2ParseError> {
        Ok(if self.has_copy_source() {
            Some(read_hg_path(on_disk, self.copy_source)?)
        } else {
            None
        })
    }

    fn flags(&self) -> Flags {
        Flags::from_bits_truncate(self.flags.get())
    }

    fn has_entry(&self) -> bool {
        self.flags().intersects(
            Flags::WDIR_TRACKED | Flags::P1_TRACKED | Flags::P2_INFO,
        )
    }

    pub(super) fn path_data(
        &self,
    ) -> Result<dirstate_map::PathData, DirstateV2ParseError> {
        if self.has_entry() {
            Ok(dirstate_map::PathData::Entry(self.assume_entry()?))
        } else if let Some(mtime) = self.cached_directory_mtime()? {
            Ok(dirstate_map::PathData::CachedDirectory { mtime })
        } else {
            Ok(dirstate_map::PathData::None)
        }
    }

    pub(super) fn cached_directory_mtime(
        &self,
    ) -> Result<Option<TruncatedTimestamp>, DirstateV2ParseError> {
        // For now we do not have code to handle the absence of
        // ALL_UNKNOWN_RECORDED, so we ignore the mtime if the flag is
        // unset.
        if self.flags().contains(Flags::DIRECTORY)
            && self.flags().contains(Flags::HAS_MTIME)
            && self.flags().contains(Flags::ALL_UNKNOWN_RECORDED)
        {
            Ok(Some(self.mtime()?))
        } else {
            Ok(None)
        }
    }

    fn synthesize_unix_mode(&self) -> u32 {
        let is_symlink = self.flags().contains(Flags::MODE_IS_SYMLINK);
        // Some platforms' libc don't have the same type (MacOS uses i32 here)
        #[allow(clippy::unnecessary_cast)]
        let file_type = if is_symlink {
            libc::S_IFLNK as u32
        } else {
            libc::S_IFREG as u32
        };
        let permissions = if is_symlink {
            0o777
        } else if self.flags().contains(Flags::MODE_EXEC_PERM) {
            0o755
        } else {
            0o644
        };
        file_type | permissions
    }

    fn mtime(&self) -> Result<TruncatedTimestamp, DirstateV2ParseError> {
        let mut m: TruncatedTimestamp = self.mtime.try_into()?;
        if self.flags().contains(Flags::MTIME_SECOND_AMBIGUOUS) {
            m.second_ambiguous = true;
        }
        Ok(m)
    }

    fn assume_entry(&self) -> Result<DirstateEntry, DirstateV2ParseError> {
        // TODO: convert through raw bits instead?
        let wc_tracked = self.flags().contains(Flags::WDIR_TRACKED);
        let p1_tracked = self.flags().contains(Flags::P1_TRACKED);
        let p2_info = self.flags().contains(Flags::P2_INFO);
        let mode_size = if self.flags().contains(Flags::HAS_MODE_AND_SIZE) {
            Some((self.synthesize_unix_mode(), self.size.into()))
        } else {
            None
        };
        let mtime = if self.flags().contains(Flags::HAS_MTIME)
            && !self.flags().contains(Flags::DIRECTORY)
        {
            Some(self.mtime()?)
        } else {
            None
        };
        let fallback_exec = if self.flags().contains(Flags::HAS_FALLBACK_EXEC) {
            Some(self.flags().contains(Flags::FALLBACK_EXEC))
        } else {
            None
        };
        let fallback_symlink =
            if self.flags().contains(Flags::HAS_FALLBACK_SYMLINK) {
                Some(self.flags().contains(Flags::FALLBACK_SYMLINK))
            } else {
                None
            };
        Ok(DirstateEntry::from_v2_data(DirstateV2Data {
            wc_tracked,
            p1_tracked,
            p2_info,
            mode_size,
            mtime,
            fallback_exec,
            fallback_symlink,
            expected_state_is_modified: self
                .flags()
                .contains(Flags::EXPECTED_STATE_IS_MODIFIED),
        }))
    }

    pub(super) fn entry(
        &self,
    ) -> Result<Option<DirstateEntry>, DirstateV2ParseError> {
        if self.has_entry() {
            Ok(Some(self.assume_entry()?))
        } else {
            Ok(None)
        }
    }

    pub(super) fn children<'on_disk>(
        &self,
        on_disk: SegmentedBytesSlice<'on_disk>,
    ) -> Result<&'on_disk [Node], DirstateV2ParseError> {
        read_nodes(on_disk, self.children)
    }

    pub(super) fn to_in_memory_node<'on_disk>(
        &self,
        on_disk: SegmentedBytesSlice<'on_disk>,
    ) -> Result<dirstate_map::Node<'on_disk>, DirstateV2ParseError> {
        Ok(dirstate_map::Node {
            children: dirstate_map::ChildNodes::OnDisk(self.children(on_disk)?),
            copy_source: self.copy_source(on_disk)?.map(Cow::Borrowed),
            data: self.path_data()?,
            descendants_with_entry_count: self
                .descendants_with_entry_count
                .get(),
            tracked_descendants_count: self.tracked_descendants_count.get(),
        })
    }

    fn from_dirstate_entry(
        entry: &DirstateEntry,
    ) -> (Flags, U32Be, PackedTruncatedTimestamp) {
        let DirstateV2Data {
            wc_tracked,
            p1_tracked,
            p2_info,
            mode_size: mode_size_opt,
            mtime: mtime_opt,
            fallback_exec,
            fallback_symlink,
            expected_state_is_modified,
        } = entry.v2_data();
        // TODO: convert through raw flag bits instead?
        let mut flags = Flags::empty();
        flags.set(Flags::WDIR_TRACKED, wc_tracked);
        flags.set(Flags::P1_TRACKED, p1_tracked);
        flags.set(Flags::P2_INFO, p2_info);
        flags
            .set(Flags::EXPECTED_STATE_IS_MODIFIED, expected_state_is_modified);
        // Some platforms' libc don't have the same type (MacOS uses i32 here)
        #[allow(clippy::unnecessary_cast)]
        let size = if let Some((m, s)) = mode_size_opt {
            let is_symlink = m & (libc::S_IFMT as u32) == libc::S_IFLNK as u32;
            let exec_perm = if is_symlink {
                // `exec_perm` is meaningless for symlinks.
                // We now set to `true` consistently, but this
                // wasn't always enforced. The readers should ignore this value.
                true
            } else {
                m & (libc::S_IXUSR as u32) != 0
            };
            flags.set(Flags::MODE_EXEC_PERM, exec_perm);
            flags.set(Flags::MODE_IS_SYMLINK, is_symlink);
            flags.insert(Flags::HAS_MODE_AND_SIZE);
            s.into()
        } else {
            0.into()
        };
        let mtime = if let Some(m) = mtime_opt {
            flags.insert(Flags::HAS_MTIME);
            if m.second_ambiguous {
                flags.insert(Flags::MTIME_SECOND_AMBIGUOUS);
            };
            m.into()
        } else {
            PackedTruncatedTimestamp::null()
        };
        if let Some(f_exec) = fallback_exec {
            flags.insert(Flags::HAS_FALLBACK_EXEC);
            if f_exec {
                flags.insert(Flags::FALLBACK_EXEC);
            }
        }
        if let Some(f_symlink) = fallback_symlink {
            flags.insert(Flags::HAS_FALLBACK_SYMLINK);
            if f_symlink {
                flags.insert(Flags::FALLBACK_SYMLINK);
            }
        }
        (flags, size, mtime)
    }

    /// Returns the [`ManifestFlags`] for this node, or `None` if it's a
    /// directory
    pub(super) fn manifest_flags(&self) -> Option<ManifestFlags> {
        if self.flags().contains(Flags::DIRECTORY) {
            return None;
        }
        Some(if self.flags().contains(Flags::MODE_IS_SYMLINK) {
            ManifestFlags::LINK
        } else if self.flags().contains(Flags::MODE_EXEC_PERM) {
            ManifestFlags::EXEC
        } else {
            ManifestFlags::EMPTY
        })
    }

    /// Returns the size of the node. For a file, this corresponds to the size
    /// of its contents in bytes, and for a directory it can be an arbitrary
    /// value.
    pub(super) fn size(&self) -> u64 {
        self.size.get().into()
    }

    /// Returns the offset for the idx-th child of this node. The caller is
    /// responsible for making sure that this node is a directory and that the
    /// index is valid for a child of this node.
    pub(super) fn child_offset(&self, idx: usize) -> usize {
        let children_slice_start = self.children.start.get();
        let child_relative_offset = idx * std::mem::size_of::<on_disk::Node>();
        u32_u(children_slice_start) + child_relative_offset
    }
}

/// Abstracts away reading into an append-only datastructure, because of the
/// need to either read from a [`SegmentedBytesSlice`] or a plain buffer when
/// mutating.
pub(super) trait AppendOnlyRead<'on_disk>: Copy {
    /// Returns the slice if it is in bounds *and* contiguous.
    fn append_only_slice(self, range: Range<usize>) -> Option<&'on_disk [u8]>;
}

impl<'on_disk> AppendOnlyRead<'on_disk> for &'on_disk [u8] {
    #[inline]
    fn append_only_slice(self, range: Range<usize>) -> Option<&'on_disk [u8]> {
        self.get(range)
    }
}

impl<'on_disk> AppendOnlyRead<'on_disk> for SegmentedBytesSlice<'on_disk> {
    #[inline]
    fn append_only_slice(self, range: Range<usize>) -> Option<&'on_disk [u8]> {
        self.contiguous_slice_opt(range)
    }
}

fn read_hg_path<'a>(
    on_disk: impl AppendOnlyRead<'a>,
    slice: PathSlice,
) -> Result<&'a HgPath, DirstateV2ParseError> {
    read_slice(on_disk, slice.start, slice.len.get()).map(HgPath::new)
}

fn read_nodes<'a>(
    on_disk: impl AppendOnlyRead<'a>,
    slice: ChildNodes,
) -> Result<&'a [Node], DirstateV2ParseError> {
    read_slice(on_disk, slice.start, slice.len.get())
}

fn read_slice<'on_disk, B, T, Len>(
    on_disk: B,
    start: Offset,
    len: Len,
) -> Result<&'on_disk [T], DirstateV2ParseError>
where
    B: AppendOnlyRead<'on_disk>,
    T: BytesCast,
    Len: TryInto<usize>,
{
    // Either `usize::MAX` would result in "out of bounds" error since a single
    // `&[u8]` cannot occupy the entire addess space.
    let start = start.get().try_into().unwrap_or(usize::MAX);
    let len = len.try_into().unwrap_or(usize::MAX);
    let bytes = match on_disk
        .append_only_slice(start..start + len * std::mem::size_of::<T>())
    {
        Some(bytes) => bytes,
        None => {
            return Err(DirstateV2ParseError::NotEnoughBytes {
                start,
                len,
                backtrace: HgBacktrace::capture(),
            });
        }
    };
    T::slice_from_bytes(bytes, len)
        .map_err(|_| DirstateV2ParseError::InvalidSlice {
            expected_len: std::mem::size_of::<T>().checked_mul(len),
            got: bytes.len(),
            backtrace: HgBacktrace::capture(),
        })
        .map(|(slice, _rest)| slice)
}

/// A function that is called for every on-disk [`Node`] being written to the
/// dirstate data file. Each node is called in order of serialization.
/// The function is called with the full path of the node, whether it's a
/// directory node and its offset in the full dirstate serialization.
///
/// Used in the context of hg-fuse to create a mapping of offset -> filenodeid,
/// with inodes being derived from offsets.
pub type WriteNodeVisit<'a> = &'a dyn Fn(&HgPath, bool, u64, bool);

/// Contains information about a V2 dirstate having been serialized
pub struct V2SerializationInfo {
    /// The new data that was serialized. Explicitly, this only contains
    /// the appended data, not the previous data for appends
    pub data: Vec<u8>,
    /// The docket metadata about the new data
    pub metadata: TreeMetadata,
    /// If this was an append and not a full write, contains the previous
    /// data size
    pub appended: Option<usize>,
}

/// Returns new data and metadata, together with whether that data should be
/// appended to the existing data file whose content is at
/// `dirstate_map.on_disk` (true), instead of written to a new data file
/// (false), and the previous size of data on disk.
pub(super) fn write(
    dirstate_map: &DirstateMap,
    write_mode: DirstateMapWriteMode,
    visit_in_order: Option<WriteNodeVisit>,
) -> Result<V2SerializationInfo, DirstateError> {
    let append = match write_mode {
        DirstateMapWriteMode::Auto => dirstate_map.write_should_append(),
        DirstateMapWriteMode::ForceNewDataFile => false,
        DirstateMapWriteMode::ForceAppend => true,
    };
    if append {
        tracing::debug!("appending to the dirstate data file");
    } else {
        tracing::debug!("creating new dirstate data file");
    }

    // This ignores the space for paths, and for nodes without an entry.
    // TODO: better estimate? Skip the `Vec` and write to a file directly?
    let size_guess = std::mem::size_of::<Node>()
        * dirstate_map.nodes_with_entry_count as usize;

    let mut writer =
        Writer { dirstate_map, append, out: Vec::with_capacity(size_guess) };

    let root_nodes = dirstate_map.root.as_ref();
    for node in root_nodes.iter() {
        // Catch some corruptions before we write to disk
        let full_path = node.full_path(dirstate_map.on_disk)?;
        let base_name = node.base_name(dirstate_map.on_disk)?;
        if full_path != base_name {
            return Err(DirstateError::RootNotAtRoot(
                full_path.to_owned(),
                HgBacktrace::capture(),
            ));
        }
    }
    let root_nodes = writer.write_nodes(root_nodes, visit_in_order)?;

    let unreachable_bytes = if append {
        dirstate_map.unreachable_bytes
    } else {
        0
    };
    let meta = TreeMetadata {
        root_nodes,
        nodes_with_entry_count: dirstate_map.nodes_with_entry_count.into(),
        nodes_with_copy_source_count: dirstate_map
            .nodes_with_copy_source_count
            .into(),
        unreachable_bytes: unreachable_bytes.into(),
        unused: [0; 4],
        ignore_patterns_hash: dirstate_map.ignore_patterns_hash,
    };
    Ok(V2SerializationInfo {
        data: writer.out,
        metadata: meta,
        appended: append.then_some(dirstate_map.old_data_size),
    })
}

struct Writer<'dmap, 'on_disk> {
    dirstate_map: &'dmap DirstateMap<'on_disk>,
    append: bool,
    out: Vec<u8>,
}

impl Writer<'_, '_> {
    fn write_nodes(
        &mut self,
        nodes: dirstate_map::ChildNodesRef,
        visit_in_order: Option<WriteNodeVisit>,
    ) -> Result<ChildNodes, DirstateError> {
        // Reuse already-written nodes if possible
        if self.append
            && let dirstate_map::ChildNodesRef::OnDisk(nodes_slice) = nodes
        {
            if nodes_slice.is_empty() {
                // Return a bogus start, only the empty len will be checked
                return Ok(ChildNodes { start: 0.into(), len: 0.into() });
            }
            let start = self
                .on_disk_offset_of(nodes_slice)
                .expect("dirstate-v2 OnDisk nodes not found within on_disk");
            let len = child_nodes_len_from_usize(nodes_slice.len());

            if let Some(visit) = visit_in_order {
                self.visit_serialized_nodes(
                    nodes_slice,
                    u32_u(start.get()),
                    visit,
                )?;
            }
            return Ok(ChildNodes { start, len });
        }

        // `dirstate_map::ChildNodes::InMemory` contains a `HashMap` which has
        // undefined iteration order. Sort to enable binary search in the
        // written file.
        let nodes = nodes.sorted();
        let nodes_len = nodes.len();

        // First accumulate serialized nodes in a `Vec`
        let mut on_disk_nodes = Vec::with_capacity(nodes_len);
        for node in nodes {
            let children = node.children(self.dirstate_map.on_disk)?;
            let full_path = node.full_path(self.dirstate_map.on_disk)?;
            self.check_children(&children, full_path)?;

            let children = self.write_nodes(children, visit_in_order)?;
            let full_path = self.write_path(full_path.as_bytes());
            let copy_source = if let Some(source) =
                node.copy_source(self.dirstate_map.on_disk)?
            {
                self.write_path(source.as_bytes())
            } else {
                PathSlice { start: 0.into(), len: 0.into() }
            };
            on_disk_nodes.push(match node {
                NodeRef::InMemory(path, node) => {
                    let (flags, size, mtime) = match &node.data {
                        dirstate_map::PathData::Entry(entry) => {
                            Node::from_dirstate_entry(entry)
                        }
                        dirstate_map::PathData::CachedDirectory { mtime } => {
                            // we currently never set a mtime if unknown file
                            // are present.
                            // So if we have a mtime for a directory, we know
                            // they are no unknown
                            // files and we
                            // blindly set ALL_UNKNOWN_RECORDED.
                            //
                            // We never set ALL_IGNORED_RECORDED since we
                            // don't track that case
                            // currently.
                            let mut flags = Flags::DIRECTORY
                                | Flags::HAS_MTIME
                                | Flags::ALL_UNKNOWN_RECORDED;
                            if mtime.second_ambiguous {
                                flags.insert(Flags::MTIME_SECOND_AMBIGUOUS)
                            }
                            (flags, 0.into(), (*mtime).into())
                        }
                        dirstate_map::PathData::None => (
                            Flags::DIRECTORY,
                            0.into(),
                            PackedTruncatedTimestamp::null(),
                        ),
                    };
                    Node {
                        children,
                        copy_source,
                        full_path,
                        base_name_start: u16::try_from(path.base_name_start())
                            // Could only panic for paths over 64 KiB
                            .expect("dirstate-v2 path length overflow")
                            .into(),
                        descendants_with_entry_count: node
                            .descendants_with_entry_count
                            .into(),
                        tracked_descendants_count: node
                            .tracked_descendants_count
                            .into(),
                        flags: flags.bits().into(),
                        size,
                        mtime,
                    }
                }
                NodeRef::OnDisk(node) => {
                    Node { children, copy_source, full_path, ..*node }
                }
            })
        }
        // … so we can write them contiguously, after writing everything else
        // they refer to.
        let start = self.current_offset();
        let len = child_nodes_len_from_usize(nodes_len);
        if let Some(visit) = visit_in_order {
            self.visit_serialized_nodes(
                &on_disk_nodes,
                u32_u(start.get()),
                visit,
            )?;
        }
        self.out.extend(on_disk_nodes.as_bytes());
        Ok(ChildNodes { start, len })
    }

    /// Called after each node's subtree is done being serialized
    fn visit_serialized_nodes(
        &mut self,
        nodes: &[Node],
        on_disk_offset: usize,
        visit_in_order: WriteNodeVisit,
    ) -> Result<(), DirstateError> {
        let write_should_append = self.dirstate_map.write_should_append();
        let on_disk = self.dirstate_map.on_disk;
        let on_disk_end = u_u32(on_disk.len());

        for (idx, node) in nodes.iter().enumerate() {
            let node_start = node.full_path.start.get();
            let full_path = if !write_should_append {
                // Vacuum or first write: all offsets point into the new buffer
                node.full_path(self.out.as_ref())?
            } else if node_start < on_disk_end {
                // Appending, path bytes reused from the existing file
                node.full_path(on_disk)?
            } else {
                // Appending, path written past the old EOF: the stored offset
                // is in final-file space, rebase it into `out`
                node.full_path_appended(&self.out, on_disk_end)?
            };
            let node_offset = idx * std::mem::size_of::<Node>();
            // We cannot have a directory with an entry
            let is_directory = !node.has_entry();
            visit_in_order(
                full_path,
                is_directory,
                u_u64(on_disk_offset + node_offset),
                write_should_append,
            );
        }
        Ok(())
    }

    /// Catch some dirstate corruptions before writing them to disk
    fn check_children(
        &mut self,
        children: &dirstate_map::ChildNodesRef,
        full_path: &HgPath,
    ) -> Result<(), DirstateError> {
        for child in children.iter() {
            let child_full_path = child.full_path(self.dirstate_map.on_disk)?;

            let prefix_length = child_full_path.len()
                // remove the filename
                - child.base_name(self.dirstate_map.on_disk)?.len();

            let child_prefix = &child_full_path.as_bytes()[..prefix_length];
            if child_prefix.last() != Some(&b'/')
                || &child_prefix[0..child_prefix.len() - 1]
                    != full_path.as_bytes()
            {
                return Err(DirstateError::BadChildPrefix {
                    child_path: child_full_path.to_owned(),
                    path: full_path.to_owned(),
                    backtrace: HgBacktrace::capture(),
                });
            }
        }
        Ok(())
    }

    /// If the given slice of items is within `on_disk`, returns its offset
    /// from the start of `on_disk`.
    fn on_disk_offset_of<T>(&self, slice: &[T]) -> Option<Offset>
    where
        T: BytesCast,
    {
        assert!(!slice.is_empty(), "trying to look up an empty slice");
        self.dirstate_map
            .on_disk
            .slice_to_offset(slice.as_bytes())
            .map(offset_from_usize)
    }

    fn current_offset(&mut self) -> Offset {
        let mut offset = self.out.len();
        if self.append {
            offset += self.dirstate_map.on_disk.len()
        }
        offset_from_usize(offset)
    }

    fn write_path(&mut self, slice: &[u8]) -> PathSlice {
        let len = path_len_from_usize(slice.len());
        // Reuse an already-written path if possible
        if self.append
            && let Some(start) = self.on_disk_offset_of(slice)
        {
            return PathSlice { start, len };
        }
        let start = self.current_offset();
        self.out.extend(slice.as_bytes());
        PathSlice { start, len }
    }
}

fn offset_from_usize(x: usize) -> Offset {
    u32::try_from(x)
        // Could only panic for a dirstate file larger than 4 GiB
        .expect("dirstate-v2 offset overflow")
        .into()
}

fn child_nodes_len_from_usize(x: usize) -> Size {
    u32::try_from(x)
        // Could only panic with over 4 billion nodes
        .expect("dirstate-v2 slice length overflow")
        .into()
}

fn path_len_from_usize(x: usize) -> PathSize {
    u16::try_from(x)
        // Could only panic for paths over 64 KiB
        .expect("dirstate-v2 path length overflow")
        .into()
}

impl From<TruncatedTimestamp> for PackedTruncatedTimestamp {
    fn from(timestamp: TruncatedTimestamp) -> Self {
        Self {
            truncated_seconds: timestamp.truncated_seconds().into(),
            nanoseconds: timestamp.nanoseconds().into(),
        }
    }
}

impl TryFrom<PackedTruncatedTimestamp> for TruncatedTimestamp {
    type Error = DirstateV2ParseError;

    fn try_from(
        timestamp: PackedTruncatedTimestamp,
    ) -> Result<Self, Self::Error> {
        Self::from_already_truncated(
            timestamp.truncated_seconds.get(),
            timestamp.nanoseconds.get(),
            false,
        )
    }
}
impl PackedTruncatedTimestamp {
    fn null() -> Self {
        Self { truncated_seconds: 0.into(), nanoseconds: 0.into() }
    }
}

/// Write a new tracked key to disk.
/// See `format.use-dirstate-tracked-hint` config help for more details.
pub fn write_tracked_key(repo: &Repo) -> Result<(), HgError> {
    // TODO move this to the dirstate itself once it grows a `dirty` flag and
    // can reason about which context it needs to write this in.
    // For now, only this fast-path needs to think about the tracked hint.
    // Use [`crate::dirstate::dirstate_map::DirstateMap::
    // use_tracked_hint`] instead of looking at the requirements once
    // refactored.
    if !repo.requirements().contains(DIRSTATE_TRACKED_HINT_V1) {
        return Ok(());
    }
    let hg_vfs = repo.hg_vfs();
    let path = Path::new("dirstate-tracked-hint");
    let mut file = hg_vfs.open_write(path)?;
    Ok(write_tracked_key_to(&mut file).when_writing_file(path)?)
}

/// Write a new dirstate tracked key to this writer. See [`write_tracked_key`].
pub fn write_tracked_key_to(
    writer: &mut (impl std::io::Write + 'static),
) -> Result<(), std::io::Error> {
    let uuid = Uuid::new_v4();
    let uuid = uuid.as_bytes();
    write_bytes!(writer, b"1\n{}\n", uuid)
}
