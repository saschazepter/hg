//! Gather code around processing and applying delta
//!
//! Terminology:
//!
//! **Full-Text:** a blob of bytes that consistitute a consisten content
//! (usually a revision)
//!
//! **Delta:** A series of "Edit" that can be applied to a Full-Text" to
//! produce another "Full-Text".
//!
//! **Edit:** An atomic unit that replace a section of the *old*
//! "Full-Text" with another.
//!
//! **Delta-Chain:** A "Full-Text" followed by a list of Delta.
//!
//! **Delta-Base:** The content a Delta applies to. It can be an explicite
//! Full-Text or a Delta-Chain.
#[cfg(feature = "edit-tree")]
use std::collections::VecDeque;
use std::debug_assert;

use byteorder::BigEndian;
use byteorder::ByteOrder;
#[cfg(feature = "edit-tree")]
use rand::RngExt;

use super::inner_revlog::RevisionBuffer;
use crate::errors::HgBacktrace;
use crate::revlog::CoreRevisionBuffer;
use crate::revlog::RevlogError;
#[cfg(feature = "edit-tree")]
use crate::utils::i32_u32;
use crate::utils::u_u32;
#[cfg(feature = "edit-tree")]
use crate::utils::u32_i32;
use crate::utils::u32_u;

/// A piece of data to insert, delete or replace in a Delta
pub trait Edit<'a>: Clone {
    /// The content of this Edit, without its position.
    type Data: EditData<'a>;

    /// build an Edit from extra information
    ///
    /// The implementation is free to discard the information it doesn't need.
    fn new_rich(
        src: SrcToken,
        start: u32,
        end: u32,
        data_pos: u32,
        data: &'a [u8],
    ) -> Self;

    /// build an Edit replacing `start..end` with `data`
    fn from_edit_data(start: u32, end: u32, data: Self::Data) -> Self;

    /// Drop the position of this Edit, keeping only its content
    fn into_edit_data(self) -> Self::Data;

    /// The start position of the chunk of data to replace
    fn start(&self) -> u32;

    /// The end position of the chunk of data to replace (open end interval)
    fn end(&self) -> u32;

    /// The data replacing the chunk
    fn data(&self) -> &'a [u8];

    /// Length of the replacing data.
    fn size(&self) -> u32;

    /// Length of the replaced data.
    fn replaced_len(&self) -> u32 {
        self.end() - self.start()
    }

    /// `true` if the DeltaPiece amount for nothing
    fn is_empty(&self) -> bool {
        self.replaced_len() == 0 && self.size() == 0
    }

    /// Length difference between the replacing data and the replaced data.
    fn len_diff(&self) -> i32 {
        self.size() as i32 - self.replaced_len() as i32
    }

    /// Adjusted start of the data to replace.
    ///
    /// The offset, taking into account the growth/shrinkage of data
    /// induced by previously applied Edit.
    fn start_offset_by(&self, offset: i32) -> u32 {
        let start = self.start() as i32 + offset;
        assert!(start >= 0, "negative chunk start should never happen");
        start as u32
    }

    /// Adjusted end of the data to replace.
    ///
    /// The offset, taking into account the growth/shrinkage of data
    /// induced by previously applied Edit.
    fn end_offset_by(&self, offset: i32) -> u32 {
        self.start_offset_by(offset) + self.size()
    }

    /// cut this Edit into two
    ///
    /// The `cut_start` argument refer to the first index in `self.data()` that
    /// remains in self. The part before cut_start is returned as a new Edit.
    fn cut_at(&mut self, cut_start: u32) -> Self;

    /// remove the `size` first bytes from the this Edit
    fn trim_prefix(&mut self, size: u32) -> i32;

    /// return a copy of this Edit adjusted by the given offset.
    ///
    /// (the offset is substracted to the piece `start` and `end`).
    fn apply_offset(&self, start_offset: i32, end_offset: i32) -> Self;

    /// push a single Edit inside a Delta, ignoring empty ones
    fn write(self, delta: &mut Vec<u8>) {
        if self.replaced_len() == 0 && self.size() == 0 {
            return;
        }
        debug_assert!(
            !(self.start() == self.end() && self.size() == 0),
            "won't write empty chunk"
        );
        delta.extend_from_slice(&u32::to_be_bytes(self.start()));
        delta.extend_from_slice(&u32::to_be_bytes(self.end()));
        delta.extend_from_slice(&u32::to_be_bytes(self.size()));
        delta.extend_from_slice(self.data());
    }
}

/// Trait defining how to handle the data associated with an Edit
/// Is used by the EditImpl structure
/// Allows abstraction for Rich or Plain Edits
///
/// It is also the content of an Edit on its own, without its position (see
/// [`Edit::Data`]), hence public.
///
/// We requires Copy on this trait as it just meant as a small and fast
/// implementation details.  We do not want complicated types that would
/// increase the complexity of the generated code.
pub trait EditData<'a>: Copy {
    /// build an Edit from extra information
    fn new_rich(src: SrcToken, data_pos: u32, data: &'a [u8]) -> Self;

    /// The data replacing the chunk
    fn data(&self) -> &'a [u8];

    /// Length of the replacing data.
    fn size(&self) -> u32;

    /// cut this Edit into two
    /// The `cut_start` argument refer to the first index in `self.data()` that
    /// remains in self. The part before cut_start is returned as a new Edit.
    fn cut_at(&mut self, cut_start: u32) -> Self;

    /// remove the `size` first bytes from this Edit
    fn trim_prefix(&mut self, size: u32);
}

/// A piece of data to insert, delete or replace in a Delta
///
/// An Edit is:
/// - an insertion when `!data.is_empty() && start == end`
/// - an deletion when `data.is_empty() && start < end`
/// - a replacement when `!data.is_empty() && start < end`
/// - not doing anything when `data.is_empty() && start == end`
///
/// EditImpl implements the Edit trait, stores position of the Edit
/// and delegates the data management logic to data, which implements
/// the EditData trait.
#[derive(Clone)]
pub struct EditImpl<D> {
    /// The start position of the chunk of data to replace
    start: u32,
    /// The end position of the chunk of data to replace (open end interval)
    end: u32,
    /// The data replacing the chunk
    data: D,
}

/// A simple Edit with only data bytes
pub type PlainEdit<'a> = EditImpl<&'a [u8]>;

/// EditData implementation for PlainEdit (data is slice of u8)
impl<'a> EditData<'a> for &'a [u8] {
    /// Build an Edit from extra information
    #[inline(always)]
    fn new_rich(_src: SrcToken, _data_pos: u32, data: &'a [u8]) -> Self {
        data
    }

    /// cut this Edit into two
    ///
    /// The `cut_start` argument refer to the first index in `self.data()` that
    /// remains in self. The part before cut_start is returned as a new Edit.
    #[inline(always)]
    fn cut_at(&mut self, cut_start: u32) -> Self {
        let (left_data, right_data) = self.split_at(u32_u(cut_start));
        *self = right_data;
        left_data
    }

    /// The data replacing the chunk
    #[inline(always)]
    fn data(&self) -> &'a [u8] {
        self
    }

    /// Length of the replacing data.
    #[inline(always)]
    fn size(&self) -> u32 {
        u_u32(self.len())
    }

    /// remove the `size` first bytes from the this Edit
    #[inline(always)]
    fn trim_prefix(&mut self, size: u32) {
        *self = &self[u32_u(size)..];
    }
}

impl std::fmt::Debug for PlainEdit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlainEdit")
            .field("start", &self.start)
            .field("end", &self.end)
            .field("size", &self.data.len())
            .finish()
    }
}

impl<'a> PlainEdit<'a> {
    /// build a PlainEdit from simple information
    ///
    /// In future commits, will get moved to Edit
    pub fn new(start: u32, end: u32, data: &'a [u8]) -> Self {
        Self { start, end, data }
    }
}

/// An identifier for which Chunk an Edit comes from.
///
/// Used within RichEdit
///
/// The 0 value is usually reserved for the base-text
pub type SrcToken = u32;

/// An Edit with information about  source and position within that source
#[derive(Debug, Copy, Clone)]
pub struct RichData<'a> {
    src: SrcToken,
    data_pos: u32,
    data: &'a [u8],
}

pub type RichEdit<'a> = EditImpl<RichData<'a>>;

impl RichEdit<'_> {
    pub(super) fn data_start(&self) -> u32 {
        self.data.data_pos
    }

    pub(super) fn data_end(&self) -> u32 {
        self.data_start() + self.size()
    }

    pub fn src(&self) -> SrcToken {
        self.data.src
    }
}

impl<'a, D> Edit<'a> for EditImpl<D>
where
    D: EditData<'a>,
{
    type Data = D;

    /// Build an Edit from extra information
    fn new_rich(
        src: SrcToken,
        start: u32,
        end: u32,
        data_pos: u32,
        data: &'a [u8],
    ) -> Self {
        Self { start, end, data: D::new_rich(src, data_pos, data) }
    }

    /// build an Edit replacing `start..end` with `data`
    fn from_edit_data(start: u32, end: u32, data: D) -> Self {
        Self { start, end, data }
    }

    /// Drop the position of this Edit, keeping only its content
    fn into_edit_data(self) -> D {
        self.data
    }

    /// The start position of the chunk of data to replace
    fn start(&self) -> u32 {
        self.start
    }

    /// The end position of the chunk of data to replace (open end interval)
    fn end(&self) -> u32 {
        self.end
    }

    /// The data replacing the chunk
    fn data(&self) -> &'a [u8] {
        self.data.data()
    }

    /// Length of the replacing data.
    fn size(&self) -> u32 {
        self.data.size()
    }

    /// cut this Edit into two
    ///
    /// The `cut_start` argument refer to the first index in `self.data()` that
    /// remains in self. The part before cut_start is returned as a new
    /// Edit.
    fn cut_at(&mut self, cut_start: u32) -> Self {
        let left_data = self.data.cut_at(cut_start);
        Self {
            // there is no need to think too hard about which section of the
            // replaced part goes in the prefix and which goes in
            // the suffix. So lets use a zero size replacement for
            // the suffix
            start: self.start,
            end: self.start,
            data: left_data,
        }
    }

    /// remove the `size` first bytes from the this Edit
    fn trim_prefix(&mut self, size: u32) -> i32 {
        assert!(size < self.size());

        self.data.trim_prefix(size);

        let old_replace = self.replaced_len();
        if old_replace < size {
            self.start = self.end;
            size as i32 - old_replace as i32
        } else {
            self.start += size;
            0
        }
    }

    /// return a copy of this Edit adjusted by the given offset.
    ///
    /// (the offset is substracted to the piece `start` and `end`).
    fn apply_offset(&self, start_offset: i32, end_offset: i32) -> Self {
        Self {
            start: (self.start as i32 - start_offset) as u32,
            end: (self.end as i32 - end_offset) as u32,
            data: self.data,
        }
    }
}

impl<'a> EditData<'a> for RichData<'a> {
    /// Build an Edit from extra information
    #[inline(always)]
    fn new_rich(src: SrcToken, data_pos: u32, data: &'a [u8]) -> Self {
        Self { src, data_pos, data }
    }

    /// The data replacing the chunk
    #[inline(always)]
    fn data(&self) -> &'a [u8] {
        self.data
    }

    /// Length of the replacing data.
    #[inline(always)]
    fn size(&self) -> u32 {
        u_u32(self.data.len())
    }

    /// cut this Edit into two
    ///
    /// The `cut_start` argument refer to the first index in `self.data()` that
    /// remains in self. The part before cut_start is returned as a new Edit.
    #[inline(always)]
    fn cut_at(&mut self, cut_start: u32) -> Self {
        assert!(cut_start > 0);
        assert!(cut_start < self.size());
        let old_pos = self.data_pos;
        self.data_pos += cut_start;

        let (left_data, right_data) = self.data.split_at(u32_u(cut_start));
        self.data = right_data;

        Self { src: self.src, data_pos: old_pos, data: left_data }
    }

    /// remove the `size` first bytes from the this Edit
    #[inline(always)]
    fn trim_prefix(&mut self, size: u32) {
        self.data_pos += size;
        self.data = &self.data[u32_u(size)..];
    }
}

/// The delta between two revisions data.
#[derive(Debug, Clone)]
pub struct Delta<'a, P>
where
    P: Edit<'a>,
{
    /// A collection of Edit to apply.
    ///
    /// Those Edit are:
    /// - ordered from the left-most replacement to the right-most replacement
    /// - non-overlapping, meaning that two chucks can not change the same
    ///   chunk of the patched data
    pub chunks: Vec<P>,
    phantom: std::marker::PhantomData<&'a P>,
}

impl<'a> Delta<'a, PlainEdit<'a>> {
    /// Create a `Delta` from bytes.
    pub fn new(data: &'a [u8]) -> Result<Self, RevlogError> {
        Self::new_rich(u32::MAX, data)
    }
}

impl<'a, D> Delta<'a, D>
where
    D: Edit<'a>,
{
    pub fn new_rich(
        src: SrcToken,
        data: &'a [u8],
    ) -> Result<Self, RevlogError> {
        let mut chunks = vec![];
        let mut data = data;
        let mut data_pos = 0u32;
        while !data.is_empty() {
            let start = BigEndian::read_u32(&data[0..]);
            let end = BigEndian::read_u32(&data[4..]);
            let len = BigEndian::read_u32(&data[8..]);
            // bark on end > MAx
            if start > end {
                return Err(RevlogError::CorruptedDelta {
                    backtrace: HgBacktrace::capture(),
                });
            }
            let available = data.len() - 12;
            if len > u_u32(available + 12) {
                return Err(RevlogError::DeltaInsertsTooMuch {
                    backtrace: HgBacktrace::capture(),
                    len,
                    available,
                });
            }
            let d = D::new_rich(
                src,
                start,
                end,
                data_pos,
                &data[12..12 + (len as usize)],
            );
            if !d.is_empty() {
                chunks.push(d);
            }
            data_pos += len;
            data = &data[12 + (len as usize)..];
        }
        Ok(Delta { chunks, phantom: std::marker::PhantomData })
    }

    /// Creates a patch for a full snapshot, going from nothing to `data`.
    pub fn full_snapshot(data: &'a [u8]) -> Self {
        let d = D::new_rich(0, 0, 0, 0, data);
        Self { chunks: vec![d], phantom: std::marker::PhantomData }
    }
}

/// An edit tree, representing a set of edits using tree
///
/// In essence, EditTrees are binary trees. Their purpose is to allow folding of
/// several deltas at once, instead of two-by-two. They allow fast overlapping
/// edits search on insertion, ideally in log2(n). The expectation is to
/// eventually significantly speed up very long folds computation, with hundreds
/// of deltas.
///
/// A leaf of the tree is an [`EditTree::Data`], containing an [`EditBlock`].
/// Each [`EditBlock`] contains one or more contiguous edits, thus we only store
/// their associated [`EditData`] object. Each [`EditTree::Pair`] stores the
/// interval covered by its children in the current sequence.
#[cfg(feature = "edit-tree")]
enum EditTree<P, D> {
    /// A Pair is a structural node of the tree, with two children
    Pair { interval: Interval<P, D> },

    /// A Data is a leaf of the tree, containing edit information
    Data { block: EditBlock<D> },
}

/// An interval from an EditTree, containing two children ; this is the inner
/// information of [`EditTree::Pair`], which is a structural node of the edit
/// tree.
#[cfg(feature = "edit-tree")]
struct Interval<P, D> {
    /// The text range covered by this interval
    range_start: u32,
    range_end: u32,

    /// Offset to be subtracted from this node's descendants.
    ///
    /// This Interval's range is already updated properly, but not
    /// its children's.
    child_offset: i32,

    /// The left child of this node, an [`EditTree`]
    left: Box<EditTree<P, D>>,

    /// The right child of this node, an [`EditTree`]
    right: Box<EditTree<P, D>>,
    /// The type of [`Edit`] going in and out of this interval
    ///
    /// The tree only stores the content of edits (`D`), but it has to know
    /// which Edit type it is built from and turned back into.
    phantom: std::marker::PhantomData<P>,
}

/// A block from an EditTree, containing several concommitant edits
#[cfg(feature = "edit-tree")]
struct EditBlock<D> {
    range_start: u32,
    range_end: u32,
    /// The content of the contiguous edits of this block, in order.
    ///
    /// Positions are not stored: the edits jointly replace
    /// `range_start..range_end`, and `into_edits` positions them from it.
    ///
    /// A `VecDeque`, since edits get added at both ends of a block.
    edits: VecDeque<D>,
}

/// Returns the provided base_pos with an additive offset
#[cfg(feature = "edit-tree")]
#[inline(always)]
fn u32_add_offset(base_pos: u32, offset: i32) -> u32 {
    i32_u32(u32_i32(base_pos).checked_add(offset).unwrap())
}

/// Returns the provided base_pos with a subtractive offset
#[cfg(feature = "edit-tree")]
#[inline(always)]
fn u32_sub_offset(base_pos: u32, offset: i32) -> u32 {
    i32_u32(u32_i32(base_pos).checked_sub(offset).unwrap())
}

#[cfg(feature = "edit-tree")]
impl<'a, P, D> Interval<P, D>
where
    P: Edit<'a, Data = D>,
    D: EditData<'a>,
{
    /// Add offset to pending offsets, and update this Interval's range
    ///
    /// Directly updates this Interval's range, and its children's update
    /// is delegated to [`Interval::propagate_offset`]. The pending offset
    /// is stored in this Interval.
    pub fn add_offset(&mut self, offset: i32) {
        self.child_offset += offset;

        self.range_start = u32_sub_offset(self.range_start, offset);
        self.range_end = u32_sub_offset(self.range_end, offset);
    }

    /// Propagate pending offset to this Interval's direct children
    ///
    /// Must be called before descending into this node (during an exploration),
    /// i.e. before manipulating this node's children; so that ranges are
    /// correct.
    pub fn propagate_offset(&mut self) {
        if self.child_offset != 0 {
            self.left.apply_offset(self.child_offset);
            self.right.apply_offset(self.child_offset);

            self.child_offset = 0;
        }
    }

    /// Deals with inserting an edit that's exactly between this interval's
    /// children and does not touch them
    fn central_insert(&mut self, edit: P) {
        let offset = edit.len_diff();
        let end_offset = u32_add_offset(edit.end(), offset);

        assert!(self.left.range_end() < edit.start());
        assert!(self.right.range_start() > end_offset);

        // add offset to sub-right interval
        self.right.apply_offset(offset);

        // create new super interval for right child and perform addition
        let new_leaf = EditTree::block_from_edit(edit);

        // TODO: introduce smarter tree balancing
        //
        // XXX in the meantime we could compute it from the input edit (like
        // e.g. `(stat + end + size)` & 1)
        let mut rng = rand::rng();
        let insert_right: bool = rng.random_bool(0.5);

        if insert_right {
            let mut right_child = EditTree::empty_block();
            std::mem::swap(self.right.as_mut(), &mut right_child);

            let mut new_node =
                EditTree::pair_from_children(new_leaf, right_child);

            std::mem::swap(&mut new_node, self.right.as_mut());
        } else {
            // insert left
            let mut left_child = EditTree::empty_block();
            std::mem::swap(self.left.as_mut(), &mut left_child);

            let mut new_node =
                EditTree::pair_from_children(left_child, new_leaf);

            std::mem::swap(&mut new_node, self.left.as_mut());
        }

        // because we updated offsets of right child
        self.range_end = self.right.range_end();
    }
}

#[cfg(feature = "edit-tree")]
impl<'a, D> EditBlock<D>
where
    D: EditData<'a>,
{
    /// Creates an empty block, used as a placeholder when moving a block out
    pub fn empty() -> Self {
        EditBlock { range_start: 0, range_end: 0, edits: VecDeque::new() }
    }

    /// Apply offsets to block (subtracting)
    pub fn apply_offset(&mut self, start_offset: i32, end_offset: i32) {
        // Edits in a block carry no position, only the block's range moves
        self.range_start = u32_sub_offset(self.range_start, start_offset);
        self.range_end = u32_sub_offset(self.range_end, end_offset);
    }

    /// Consumes this block into its edits, positioned to replace the block's
    /// range: all but the last are insertions at `range_start`, the last one
    /// covers `range_start..range_end`.
    pub fn into_edits<P: Edit<'a, Data = D>>(self) -> Vec<P> {
        let EditBlock { range_start, range_end, mut edits } = self;

        let Some(last) = edits.pop_back() else {
            return vec![];
        };

        let mut result: Vec<P> = edits
            .into_iter()
            .map(|data| P::from_edit_data(range_start, range_start, data))
            .collect();
        result.push(P::from_edit_data(range_start, range_end, last));

        result
    }

    /// Integrate another block in this block, to its right: `other` must
    /// start where this block ends.
    pub fn merge_with_block(&mut self, mut other: EditBlock<D>) {
        assert!(other.range_start == self.range_end);

        self.range_end = other.range_end;
        self.edits.append(&mut other.edits);
    }

    /// Adds an [`Edit`] to the end of its edit list
    ///
    /// Converts it to [`EditData`], the underlying data of the edit, discarding
    /// any positional information, which wouldn't have meaning anymore
    pub fn append_edit<P: Edit<'a, Data = D>>(&mut self, edit: P) {
        self.range_end = edit.end();
        self.edits.push_back(edit.into_edit_data());
    }

    /// Adds an [`Edit`] at the start of its edit list
    ///
    /// Converts it to [`EditData`], the underlying data of the edit, discarding
    /// any positional information, which wouldn't have meaning anymore
    pub fn prepend_edit<P: Edit<'a, Data = D>>(&mut self, edit: P) {
        self.range_start = edit.start();
        self.edits.push_front(edit.into_edit_data());
    }

    /// Predicate: edit is touching self and only self
    fn split_edit_with_overlap<P: Edit<'a, Data = D>>(
        &self,
        mut edit: P,
    ) -> (Option<P>, Option<P>, Option<P>) {
        let start = self.range_start;
        let end = self.range_end;

        let mut left_edit = None;
        let mut central_edit = None;
        let mut right_edit = None;

        // Offset of the edit before being cut, at it will be used to represent
        // the full edit's end position after being applied
        let edit_offset = edit.len_diff();

        let edit_start = edit.start();
        if edit_start < start {
            // there's a left part
            let before_length = start - edit_start;
            if before_length == edit.size() {
                // left only
                return (Some(edit), None, None);
            }

            let left = EditTree::split_edit(&mut edit, before_length);
            left_edit = Some(left);
        }

        // Edit's end position ; computed based on pre-saved offset, because
        // we still need to account for the full offset (left + remaining edit)
        let end_offset = u32_add_offset(edit.end(), edit_offset);

        if end < end_offset {
            // there's a right part
            let after_length = end_offset - end;
            let edit_length = edit.size();
            if after_length == edit_length {
                // right only
                right_edit = Some(edit)
            } else {
                let central =
                    EditTree::split_edit(&mut edit, edit_length - after_length);
                central_edit = Some(central);
                right_edit = Some(edit);
            }
        } else {
            // push middle part
            central_edit = Some(edit);
        }

        (left_edit, central_edit, right_edit)
    }

    /// Predicate: edit is touching this block (and only this block)
    fn apply_edit_to_connected_block<P: Edit<'a, Data = D>>(
        &mut self,
        edit: P,
    ) {
        let (left, inside, right) = self.split_edit_with_overlap(edit);

        if let Some(left) = left {
            self.apply_offset(left.len_diff(), left.len_diff());
            self.prepend_edit(left);
        }

        if let Some(inside) = inside {
            self.apply_offset(0, inside.len_diff());
        }

        if let Some(right) = right {
            self.append_edit(right);
        }
    }
}

/// Different positions of the edit to insert compared to our current tree
#[cfg(feature = "edit-tree")]
enum InsertionCases {
    /// Edit does not touch the tree, and is to its left
    DisjointToLeft,
    /// Edit does not touch the tree, and is to its right
    DisjointToRight,
    /// Edit touches (with ou without overlapping) the tree
    Joint,
}

#[cfg(feature = "edit-tree")]
impl<'a, P, D> EditTree<P, D>
where
    P: Edit<'a, Data = D>,
    D: EditData<'a>,
{
    /// Creates a tree with a single empty block
    ///
    /// Meant to be used as a placeholder for copy
    fn empty_block() -> Self {
        EditTree::Data { block: EditBlock::empty() }
    }

    /// Creates a tree with a single block from an edit
    pub fn block_from_edit(edit: P) -> Self {
        EditTree::Data {
            block: EditBlock {
                range_start: edit.start(),
                range_end: edit.end(),
                edits: VecDeque::from([edit.into_edit_data()]),
            },
        }
    }

    /// Creates a tree interval from two children (i.e. creates a tree from two
    /// subtrees)
    pub fn pair_from_children(
        left_child: EditTree<P, D>,
        right_child: EditTree<P, D>,
    ) -> Self {
        debug_assert!(left_child.range_end() < right_child.range_start());
        Self::Pair {
            interval: Interval {
                range_start: left_child.range_start(),
                range_end: right_child.range_end(),
                child_offset: 0,
                left: Box::new(left_child),
                right: Box::new(right_child),
                phantom: std::marker::PhantomData,
            },
        }
    }

    /// Start position of the range covered by this tree
    pub fn range_start(&self) -> u32 {
        match self {
            EditTree::Pair { interval } => interval.range_start,
            EditTree::Data { block } => block.range_start,
        }
    }

    /// End position of the range covered by this tree
    pub fn range_end(&self) -> u32 {
        match self {
            EditTree::Pair { interval } => interval.range_end,
            EditTree::Data { block } => block.range_end,
        }
    }

    /// Checks if this tree is a single block
    pub fn is_block(&self) -> bool {
        match self {
            EditTree::Pair { interval: _ } => false,
            EditTree::Data { block: _ } => true,
        }
    }

    /// Returns this tree as a mutable block
    pub fn as_block(&mut self) -> &mut EditBlock<D> {
        match self {
            EditTree::Pair { interval: _ } => unreachable!(
                "cannot call as_block on a tree that is not a block"
            ),
            EditTree::Data { block } => block,
        }
    }

    /// Returns this tree as a mutable interval
    fn as_pair(&mut self) -> &mut Interval<P, D> {
        match self {
            EditTree::Pair { interval } => interval,
            _ => {
                unreachable!("cannot call as_pair on a tree that is not a pair")
            }
        }
    }

    /// Turns this tree into a block
    fn into_block(self) -> EditBlock<D> {
        match self {
            EditTree::Pair { interval: _ } => unreachable!(
                "cannot turn an tree that is not a block into a block"
            ),
            EditTree::Data { block } => block,
        }
    }

    /// Creates an [`EditTree`] from a single [`Delta`] object
    pub fn from_delta(delta: Delta<'a, P>) -> Self {
        // check for empty delta
        if delta.is_empty() {
            panic!("cannot create an EditTree from an empty Delta");
        }

        let mut iterator = delta.chunks.into_iter();

        let first_edit = iterator.next().expect("was expecting an edit");
        let mut root = EditTree::block_from_edit(first_edit);

        for edit in iterator {
            root.insert(edit);
        }

        root
    }

    /// Turns this tree into a new Delta object
    pub fn into_delta(self) -> Delta<'a, P> {
        let mut stack = vec![];
        let mut chunks = vec![];

        stack.push(self);

        while let Some(current_node) = stack.pop() {
            match current_node {
                EditTree::Pair { mut interval } => {
                    interval.propagate_offset();
                    stack.push(*interval.right);
                    stack.push(*interval.left);
                }
                EditTree::Data { block } => {
                    chunks.append(&mut block.into_edits());
                }
            }
        }

        Delta { chunks, phantom: std::marker::PhantomData }
    }

    /// Applies the specified offset to this tree and its descendants
    fn apply_offset(&mut self, offset: i32) {
        if offset == 0 {
            return;
        }

        match self {
            EditTree::Pair { interval } => {
                interval.add_offset(offset);
            }
            EditTree::Data { block } => {
                block.apply_offset(offset, offset);
            }
        }
    }

    /// Splits the provided edit at the `cut_start` position in its data
    /// sequence Returns the left part as a new edit, while the provided
    /// edit is updated in-place with the remainder
    /// Positions of the edit are updated accordingly. If `cut_start` is longer
    /// than the replaced span on the original sequence, the right part will be
    /// represented as an insertion.
    fn split_edit(edit: &mut P, cut_start: u32) -> P {
        let initial_start = edit.start();

        let mut left_part = edit.cut_at(cut_start);

        /* Computed from: (below is a representation of the original edit)
           [s   x    e[
                |
           [s   c                  e+off]

           s = start of edit ; e = end of edit ;
           e+off = end of edit including offset (same as start + size)

           c = start + cut_start
           left part end = min(c, e)
        */
        let left_end =
            edit.end().min(cut_start.checked_add(initial_start).unwrap());

        // we want an additive offset, so we negate it
        let left_end_to_offset =
            -u32_i32(left_end.checked_sub(left_part.start()).unwrap());

        left_part = left_part.apply_offset(0, left_end_to_offset);
        *edit = edit.apply_offset(left_end_to_offset, 0);

        left_part
    }

    /// Folds this interval with its right child, returning the left child
    fn fold_with_right(&mut self) -> EditTree<P, D> {
        assert!(!self.is_block());
        self.as_pair().propagate_offset();

        let mut left_child = EditTree::empty_block();
        std::mem::swap(self.as_pair().left.as_mut(), &mut left_child);

        let mut right_child = EditTree::empty_block();
        std::mem::swap(self.as_pair().right.as_mut(), &mut right_child);
        std::mem::swap(&mut right_child, self);

        left_child
    }

    /// Folds this interval with its left child, returning the right child
    fn fold_with_left(&mut self) -> EditTree<P, D> {
        assert!(!self.is_block());
        self.as_pair().propagate_offset();

        let mut right_child = EditTree::empty_block();
        std::mem::swap(self.as_pair().right.as_mut(), &mut right_child);

        let mut left_child = EditTree::empty_block();
        std::mem::swap(self.as_pair().left.as_mut(), &mut left_child);
        std::mem::swap(&mut left_child, self);

        right_child
    }

    /// Assumes the right child is a block, touching the left child
    /// Assumes self is an interval, which might be replaced with a block
    fn merge_children(&mut self) {
        assert!(!self.is_block());

        let interval = self.as_pair();
        interval.propagate_offset();

        assert!(interval.right.is_block());
        assert!(interval.left.range_end() == interval.right.range_start());

        let mut right_leaf = EditBlock::empty();
        std::mem::swap(interval.right.as_block(), &mut right_leaf);

        if interval.left.is_block() {
            interval.left.as_block().merge_with_block(right_leaf);
        } else {
            let left_leaf = interval.left.rightmost_block().as_block();
            left_leaf.merge_with_block(right_leaf);
            interval.left.update_parent_ranges_rightmost_block();
        }

        // ignore returned right child, as it's empty now
        self.fold_with_left();
    }

    /// Fetches the left-most block in this tree, removes it, and returns it
    fn extract_leftmost_block(&mut self) -> EditTree<P, D> {
        // fetch block, fold, update offsets of parents
        // special case: we're the parent of leftmost, we fold
        assert!(!self.is_block());

        self.as_pair().propagate_offset();

        if self.as_pair().left.is_block() {
            // deal separately with this
            self.fold_with_right()
        } else {
            let mut last_node = self.as_pair().left.as_mut();
            let mut depth = 1; // we already descended by one by taking self.left.as_pair()

            while !last_node.as_pair().left.is_block() {
                last_node.as_pair().propagate_offset();
                last_node = last_node.as_pair().left.as_mut();
                depth += 1;
            }

            let left_leaf = last_node.fold_with_right();
            let new_start = last_node.range_start();

            // then, update parent ranges
            let mut current_tree = self;
            let mut idx = 0;
            while !current_tree.is_block() && idx < depth {
                current_tree.as_pair().range_start = new_start;
                current_tree = current_tree.as_pair().left.as_mut();
                idx += 1;
            }

            left_leaf
        }
    }

    /// Returns the right-most block in this tree
    fn rightmost_block(&mut self) -> &mut EditTree<P, D> {
        if self.is_block() {
            return self;
        }

        self.as_pair().propagate_offset();

        let mut cur_leaf = self.as_pair().right.as_mut();
        while !cur_leaf.is_block() {
            cur_leaf.as_pair().propagate_offset();
            cur_leaf = cur_leaf.as_pair().right.as_mut();
        }
        cur_leaf
    }

    /// Updates the interval ranges of the ascendency of this tree's right-most
    /// block This is called after the block undergoes an update (edit
    /// insertion)
    fn update_parent_ranges_rightmost_block(&mut self) {
        if self.is_block() {
            return;
        }

        self.as_pair().propagate_offset();

        let mut range_end = self.range_end();

        let mut cur_leaf = self.as_pair().right.as_mut();
        while !cur_leaf.is_block() {
            cur_leaf.as_pair().propagate_offset();
            cur_leaf = cur_leaf.as_pair().right.as_mut();
        }

        if range_end != cur_leaf.range_end() {
            // update, otherwise just skip
            range_end = cur_leaf.range_end();
            let mut cur_node = self;
            while !cur_node.is_block() {
                cur_node.as_pair().range_end = range_end;
                cur_node = cur_node.as_pair().right.as_mut();
            }
        }
    }

    /// Handles the insertion of an edit that is to the left of current self,
    /// and does not touch it.
    ///
    /// Implementation is free to place the new block wherever fits in the
    /// current tree, but the created block will be the new left-most block
    /// of the tree (self).
    fn left_outer_insert(&mut self, edit: P) {
        assert!(
            (u32_add_offset(edit.end(), edit.len_diff())) < self.range_start()
        );

        let offset = edit.len_diff();

        self.apply_offset(offset);

        let mut current_left = self;
        while !current_left.is_block() {
            current_left.as_pair().propagate_offset();
            current_left.as_pair().range_start = edit.start();
            current_left = current_left.as_pair().left.as_mut();
        }

        assert!(current_left.range_start() > edit.end());

        let new_leaf = EditTree::block_from_edit(edit);
        let mut left_leaf = EditTree::empty_block();
        std::mem::swap(current_left, &mut left_leaf);

        let mut new_node = EditTree::pair_from_children(new_leaf, left_leaf);

        std::mem::swap(&mut new_node, current_left);
    }

    /// Handles the insertion of an edit that is to the right of current self,
    /// and does not touch it. Implementation is free to place the new block
    /// wherever fits in the current tree, but the created block will be
    /// the new right-most block of the tree (self).
    fn right_outer_insert(&mut self, edit: P) {
        assert!(edit.start() > self.range_end());

        let mut current_right = self;
        while !current_right.is_block() {
            current_right.as_pair().propagate_offset();
            current_right.as_pair().range_end = edit.end();
            current_right = current_right.as_pair().right.as_mut();
        }

        assert!(current_right.is_block());
        assert!(current_right.range_end() < edit.start());

        let new_right_leaf = EditTree::block_from_edit(edit);

        let mut new_left_leaf = EditTree::empty_block();
        std::mem::swap(current_right, &mut new_left_leaf);

        let mut new_node =
            EditTree::pair_from_children(new_left_leaf, new_right_leaf);

        std::mem::swap(&mut new_node, current_right);
    }

    /// Process edit filling gap between this interval's children
    /// This is part of EditTree and not interval, because we might turn
    /// this interval into a block
    fn handle_gap_fill_to_left(&mut self, edit: P) {
        let mut remainder = Some(edit);
        let current_root = self.as_pair();

        while let Some(mut edit) = remainder {
            let mut end_offset = (edit.end() as i32 + edit.len_diff()) as u32;

            // get edit to insert on the left / determine if it's the last run
            let left: P;
            if end_offset > current_root.right.range_start() {
                // we need to cut, because we're overlapping right child
                let cut_point = current_root.right.range_start() - edit.start();
                left = EditTree::split_edit(&mut edit, cut_point);
                remainder = Some(edit);
            } else {
                left = edit;
                remainder = None;
            }

            let left_offset = left.len_diff();

            // handle insertion of left part
            if current_root.left.is_block() {
                current_root
                    .left
                    .as_block()
                    .apply_edit_to_connected_block(left);
            } else {
                current_root.left.insert(left);
            }

            // apply offsets
            current_root.right.apply_offset(left_offset);
            end_offset = (end_offset as i32 - left_offset) as u32;

            // deal with touching part, if any
            if end_offset >= current_root.right.range_start() {
                // special case: right is block, need to fold self
                if current_root.right.is_block() {
                    // insert trailing edit into right block
                    if let Some(edit) = remainder {
                        current_root
                            .right
                            .as_block()
                            .apply_edit_to_connected_block(edit);
                    }

                    // folding self
                    self.merge_children();

                    // exit after fold
                    return;
                } else {
                    // get the touching block from left child
                    let left_leaf =
                        current_root.left.rightmost_block().as_block();

                    // then the one from right child
                    let right_node_leftmost_leaf = current_root
                        .right
                        .extract_leftmost_block()
                        .into_block();

                    left_leaf.merge_with_block(right_node_leftmost_leaf);

                    current_root.left.update_parent_ranges_rightmost_block();
                }
            }

            current_root.range_start = current_root.left.range_start();
            current_root.range_end = current_root.right.range_end();
        }
    }

    /// Determines if the current edit touches this tree (self), or if not,
    /// on which side is it (left or right)
    pub fn determine_position_of_edit(&self, edit: &P) -> InsertionCases {
        let end_offset = u32_add_offset(edit.end(), edit.len_diff());
        if end_offset < self.range_start() {
            InsertionCases::DisjointToLeft
        } else if edit.start() > self.range_end() {
            InsertionCases::DisjointToRight
        } else {
            InsertionCases::Joint
        }
    }

    /// Inserts an edit in this tree
    pub fn insert(&mut self, edit: P) {
        use InsertionCases as I;

        let case = self.determine_position_of_edit(&edit);
        match case {
            I::DisjointToLeft => {
                // Create a new parent and insert to the left of current self
                self.left_outer_insert(edit);
            }
            I::DisjointToRight => {
                // Create a new parent and insert to the right of current self
                self.right_outer_insert(edit);
            }
            I::Joint if self.is_block() => {
                // If it's a block, there's no tree to descend into. Insert.
                self.as_block().apply_edit_to_connected_block(edit);
            }
            I::Joint => {
                // it's an interval !
                let interval = self.as_pair();
                interval.propagate_offset();

                let left_child = interval.left.as_mut();
                let right_child = interval.right.as_mut();

                let pos_rel_to_right_child =
                    right_child.determine_position_of_edit(&edit);
                let pos_rel_to_left_child =
                    left_child.determine_position_of_edit(&edit);

                // Here, no outer insert possible
                //
                // Four different possible scenarii:
                //  - we have an edit only overlapping left child
                //  - or an edit only overlapping right child
                //  => in both cases, we either descend if child is an interval,
                //     or insert if child is a block
                //  - we have an isolated edit between both children
                //  - we have a gap-filling edit, that fully connects both
                //    children
                match (pos_rel_to_left_child, pos_rel_to_right_child) {
                    // not touching any child means being in the center
                    (I::DisjointToRight, I::DisjointToLeft) => {
                        interval.central_insert(edit);
                    }

                    // right-only overlap
                    (I::DisjointToRight, I::Joint) => {
                        right_child.insert(edit);
                        interval.range_end = right_child.range_end();
                    }

                    // left-only overlap
                    (I::Joint, I::DisjointToLeft) => {
                        right_child.apply_offset(edit.len_diff());

                        left_child.insert(edit);

                        interval.range_start = left_child.range_start();
                        interval.range_end = right_child.range_end();
                    }

                    // both children overlap
                    (I::Joint, I::Joint) => {
                        self.handle_gap_fill_to_left(edit);
                    }

                    // other cases, like outer inserts, were handled before
                    (_, _) => unreachable!(
                        "all cases for insertion on node are supposed to have been handled"
                    ),
                }
            }
        }
    }

    /// Inserts a whole Delta (with sorted edits) in this tree
    pub fn insert_delta(&mut self, delta: Delta<'a, P>) {
        for edit in delta.chunks.into_iter() {
            self.insert(edit);
        }
    }
}

impl<'a, P> Delta<'a, P>
where
    P: Edit<'a>,
{
    /// Create and empty Delta
    pub fn empty() -> Self {
        Self { chunks: vec![], phantom: std::marker::PhantomData }
    }

    /// True if this piece replace nothing with nothing
    ///
    /// Such pieces don't carry information and can be ignored.
    pub(super) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// full text size change implied by this Delta
    pub(super) fn len_diff(&self) -> i32 {
        self.chunks.iter().map(|p| p.len_diff()).sum()
    }

    /// Apply the Delta to some Full-Text,
    pub fn apply<T>(
        &self,
        buffer: &mut dyn RevisionBuffer<Target = T>,
        initial: &[u8],
    ) {
        self.apply_with_offset(buffer, initial, 0)
    }

    /// Apply the patch to some data with some offset
    ///
    /// We apply on a subset of the base content where a prefix of `offset`
    /// bytes is missing.
    ///
    /// The applied patch is still fully apply (and should not overlap with the
    /// skipped offset).
    fn apply_with_offset<T>(
        &self,
        buffer: &mut dyn RevisionBuffer<Target = T>,
        initial: &[u8],
        offset: u32,
    ) {
        let mut last: usize = 0;
        for p in self.chunks.iter() {
            let o_start = u32_u(p.start() - offset);
            let slice = &initial[last..o_start];
            buffer.extend_from_slice(slice);
            buffer.extend_from_slice(p.data());
            last = u32_u(p.end() - offset);
        }
        buffer.extend_from_slice(&initial[last..]);
    }

    /// Return a Vec<u8> with the result of a this patch application
    ///
    /// The specify offset match the semantic used by `apply_with_offset`.
    pub(super) fn as_applied(
        &self,
        initial: &[u8],
        offset: u32,
        target_size: u32,
    ) -> Vec<u8> {
        let mut buffer = CoreRevisionBuffer::new();
        buffer.resize(u32_u(target_size));
        self.apply_with_offset(&mut buffer, initial, offset);
        buffer.finish()
    }

    /// Combine two Delta into a single Delta.
    ///
    /// Applying consecutive Delta can lead to waste of time and memory
    /// as the changes introduced by one Delta can be overridden by the next.
    /// Combining Delta optimizes the whole patching sequence.
    ///
    /// In this method, self is the "low" delta applying so a "base", and
    /// `other` is the "high" delta, apply to the result of applying "low"
    /// on "base".
    pub fn combine(mut self, other: Self) -> Self {
        if self.chunks.is_empty() {
            return other;
        } else if other.chunks.is_empty() {
            return self;
        }
        // every delta-piece in "high" has an opportunity to slice a delta-piece
        // in "low", creating an extra part. (this is true even if the
        // "low" delta only have one delta-piece, it could be
        // sliced over and over in more pieces.
        //
        // We precise the Vec that collect the result of the combination to the
        // maximum number of chunk that might be created.
        let mut chunks =
            Vec::with_capacity(self.chunks.len() + 2 * other.chunks.len());

        // Keep track of each growth/shrinkage resulting from applying a chunk
        // in order to adjust the start/end of subsequent chunks.
        let mut offset = 0i32;

        // Keep track of the chunk of self.chunks to process.
        let mut pos = 0;

        let mut push = |p: P| {
            if !p.is_empty() {
                chunks.push(p);
            }
        };

        // For each chunk of `other`, chunks of `self` are processed
        // until they start after the end of the current chunk.
        for high in other.chunks.into_iter() {
            // Add chunks of `self` that start before this chunk of `other`
            // without overlap.
            while pos < self.chunks.len()
                && self.chunks[pos].end_offset_by(offset) <= high.start()
            {
                let first = self.chunks[pos].clone();
                offset += first.len_diff();
                push(first);
                pos += 1;
            }

            // The current chunk of `self` starts before this chunk of `other`
            // with overlap.
            // The left-most part of data is added as an insertion chunk.
            // The right-most part data is kept in the chunk.
            if pos < self.chunks.len()
                && self.chunks[pos].start_offset_by(offset) < high.start()
            {
                let current = &mut self.chunks[pos];
                let cut_point = high.start() - current.start_offset_by(offset);
                let left = current.cut_at(cut_point);
                offset += left.len_diff();

                push(left);

                // There is no index incrementation because the right-most part
                // needs further examination.
            }

            // At this point remaining chunks of `self` starts after
            // the current chunk of `other`.

            // `start_offset` will be used to adjust the start of the current
            // chunk of `other`.
            // Offset tracking continues with `end_offset` to adjust the end
            // of the current chunk of `other`.
            let mut next_offset = offset;

            // Discard the chunks of `self` that are totally overridden
            // by the current chunk of `other`
            while pos < self.chunks.len()
                && self.chunks[pos].end_offset_by(next_offset) <= high.end()
            {
                let first = &self.chunks[pos];
                next_offset += first.len_diff();
                pos += 1;
            }

            // Truncate the left-most part of chunk of `self` that overlaps
            // the current chunk of `other`.
            if pos < self.chunks.len()
                && self.chunks[pos].start_offset_by(next_offset) < high.end()
            {
                let first = &mut self.chunks[pos];

                let mask_size = high.end() - first.start_offset_by(next_offset);
                next_offset += first.trim_prefix(mask_size);
            }

            // Add the chunk of `other` with adjusted position.
            push(high.apply_offset(offset, next_offset));

            // Go back to normal offset tracking for the next `o` chunk
            offset = next_offset;
        }

        // Add remaining chunks of `self`.
        for elt in &self.chunks[pos..] {
            push(elt.clone());
        }
        Delta { chunks, phantom: std::marker::PhantomData }
    }
}

impl<'a> Delta<'a, RichEdit<'a>> {
    pub(super) fn into_iter_from_base(
        self,
        initial: &'a [u8],
    ) -> impl Iterator<Item = RichEdit<'a>> {
        let mut chunks = self.chunks.into_iter();
        let mut next = chunks.next();
        let mut last: usize = 0;

        std::iter::from_fn(move || {
            if let Some(current) = &next {
                let o_start = u32_u(current.start());
                if last < o_start {
                    let data = &initial[last..o_start];
                    let pos = last;
                    last = o_start;
                    Some(RichEdit::new_rich(0, 0, 0, u_u32(pos), data))
                } else {
                    last = u32_u(current.end());
                    let ret = next.take().expect("in a Some(_) close");
                    next = chunks.next();
                    Some(ret)
                }
            } else if last < initial.len() {
                let data = &initial[last..];
                let pos = last;
                last = initial.len();
                Some(RichEdit::new_rich(0, 0, 0, u_u32(pos), data))
            } else {
                None
            }
        })
    }
}

/// Combine a list of Deltas into a single Delta "optimized".
///
/// Content from different Delta will still appears in different
/// Edit, so the result if not "minimal". However it is "optiomized"
/// in terms of application as it only contains non overlapping Edit.
pub(super) fn fold_deltas<'a, P>(deltas: Vec<Delta<'a, P>>) -> Delta<'a, P>
where
    P: Edit<'a>,
{
    let full_size = deltas.len();

    #[cfg(not(feature = "edit-tree"))]
    let mut deltas = deltas.into_iter();
    #[cfg(not(feature = "edit-tree"))]
    return fold_deltas_inner(&mut deltas, full_size);

    #[cfg(feature = "edit-tree")]
    return fold_deltas_inner_tree(deltas, full_size);
}

/// Fold deltas two-by-two
#[cfg(not(feature = "edit-tree"))]
fn fold_deltas_inner<'a, P, I>(deltas: &mut I, size: usize) -> Delta<'a, P>
where
    P: Edit<'a>,
    I: ExactSizeIterator<Item = Delta<'a, P>>,
{
    if size <= 1 {
        deltas.next().unwrap_or_else(|| Delta::empty())
    } else {
        let left_size = size / 2;
        let right_size = size - left_size;
        let left_res = fold_deltas_inner(deltas, left_size);
        let right_res = fold_deltas_inner(deltas, right_size);
        left_res.combine(right_res)
    }
}

/// Fold deltas using EditTree instead of the two-by-two approach
#[cfg(feature = "edit-tree")]
fn fold_deltas_inner_tree<'a, P>(
    mut deltas: Vec<Delta<'a, P>>,
    size: usize,
) -> Delta<'a, P>
where
    P: Edit<'a>,
{
    if size <= 1 {
        return deltas.pop().unwrap_or_else(|| Delta::empty());
    }

    let base_delta = deltas.pop().unwrap();
    let mut tree = EditTree::from_delta(base_delta);

    for delta in deltas.into_iter().rev() {
        tree.insert_delta(delta);
    }

    tree.into_delta()
}

/// Internals of this module exposed to the `patch` benchmark.
///
/// Only compiled with the `bench` feature, so that these functions stay
/// private in regular builds.
#[cfg(feature = "bench")]
pub mod bench {
    use super::Delta;
    use super::Edit;

    /// Public entry point to [`super::fold_deltas`].
    pub fn fold_deltas<'a, P>(deltas: Vec<Delta<'a, P>>) -> Delta<'a, P>
    where
        P: Edit<'a>,
    {
        super::fold_deltas(deltas)
    }
}

/// Build the full data of a revision out its snapshot
/// and its deltas.
pub fn build_data_from_deltas<T>(
    buffer: &mut dyn RevisionBuffer<Target = T>,
    snapshot: &[u8],
    deltas: &[impl AsRef<[u8]>],
) -> Result<(), RevlogError> {
    if deltas.is_empty() {
        buffer.extend_from_slice(snapshot);
        return Ok(());
    }
    let patches = self::deltas(deltas);
    let patch = fold_deltas(patches?);
    patch.apply(buffer, snapshot);
    Ok(())
}

/// Parse the Deltas from their binary form.
pub(super) fn deltas<D>(
    deltas: &[D],
) -> Result<Vec<Delta<'_, PlainEdit<'_>>>, RevlogError>
where
    D: AsRef<[u8]>,
{
    deltas.iter().map(|d| Delta::new(d.as_ref())).collect()
}

/// apply a chain of Delta in binary form to a Full-Text
#[allow(dead_code)]
pub(super) fn apply_chain<D>(
    full_text: &[u8],
    delta_chain: &[D],
    target_size: u32,
) -> Result<Vec<u8>, RevlogError>
where
    D: AsRef<[u8]>,
{
    let deltas = deltas(delta_chain)?;
    let projected = fold_deltas(deltas);
    Ok(projected.as_applied(full_text, 0, target_size))
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::prelude::*;

    use super::*;

    impl PartialOrd for TestChain {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    const MIN_SIZE: usize = 1;
    const MAX_SIZE: usize = 10;

    /// represent a chain of deltas usable for test.
    ///
    /// - the full text size is alway betwen 1 and 10,
    /// - content from the full text are bytes in the [0, 9] range,
    /// - content from patch N are bytes in the [10 * N, 10 * N + 9].
    #[derive(Debug, Clone, Eq, PartialEq)]
    struct TestChain {
        /// the "Full-Text" initial size
        initial_size: u8,
        /// The "Deltas" involved in the chain
        deltas: Vec<TestDelta>,
    }

    #[derive(Debug, Clone, Eq, PartialEq)]
    struct TestDelta {
        /// The size of the Full-Text this Delta applies to.
        src_size: u8,
        /// The size of the Full-Text resulting from applying this delta.
        dst_size: u8,
        /// The Delta-Pieces that compose this delta (alway have at least one).
        pieces: Vec<TestPiece>,
    }

    #[derive(Debug, Clone, Eq, PartialEq)]
    struct TestPiece {
        /// offset in the "Base" we start replacing.
        pos: u8,
        /// the size of the section in the "Base" we replace.
        old_size: u8,
        /// the size of the new section that get inserted.
        new_size: u8,
    }

    impl TestChain {
        /// turn into a "simplified" expression into a TestChain
        ///
        /// The delta_spec express the chain as slice de delta, each expressed
        /// as a slice of three item tuple: (pos, old_size, new_size)
        ///
        /// The actual bytes used for the full text and delta are automatically
        /// computed (see [`TestChain`] for details).
        fn new(
            initial_size: usize,
            deltas_spec: &[&[(usize, usize, usize)]],
        ) -> Self {
            assert!(MIN_SIZE <= initial_size);
            assert!(initial_size <= MAX_SIZE);
            let mut deltas = vec![];
            let mut src_size = initial_size as u8;
            for d_spec in deltas_spec.iter() {
                let mut new_size: i8 = src_size as i8;
                let mut pieces = vec![];
                for (pos, old, new) in d_spec.iter() {
                    new_size += *new as i8;
                    new_size -= *old as i8;
                    pieces.push(TestPiece {
                        pos: *pos as u8,
                        old_size: *old as u8,
                        new_size: *new as u8,
                    })
                }
                deltas.push(TestDelta {
                    src_size,
                    dst_size: new_size as u8,
                    pieces,
                });
                src_size = new_size as u8;
            }
            Self { initial_size: initial_size as u8, deltas }
        }

        fn random(seed: u64) -> Self {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let mut src_size = (rng.random::<u8>() % 9u8) + 1u8;
            let mut chain =
                TestChain { initial_size: src_size, deltas: vec![] };
            for _ in 1..(rng.random::<u8>() % 24) + 1u8 {
                let size_change = (rng.random::<u8>() % 7) as i8 - 3;
                let next_size = ((src_size as i8) + size_change)
                    .max(MIN_SIZE as i8)
                    .min(MAX_SIZE as i8) as u8;
                let size_change = next_size as i8 - src_size as i8;
                assert!(next_size <= 10);
                assert!(1 <= next_size);

                let mut d =
                    TestDelta { src_size, dst_size: next_size, pieces: vec![] };

                let max_pos = src_size + 1;
                let nb_pick = rng.random_range(1..10);
                let mut selected_pos = crate::FastHashSet::default();
                for _ in 0..nb_pick {
                    let picked = rng.random_range(0..max_pos);
                    selected_pos.insert(picked);
                }
                let mut used_pos: Vec<u8> = selected_pos.into_iter().collect();
                used_pos.sort();
                used_pos.reverse();

                let mut tmp_patches = vec![];
                let mut current_size_change: i8 = 0;

                while let Some(start) = used_pos.pop() {
                    // select the end of the range
                    let end = if rng.random::<bool>() {
                        used_pos.pop().unwrap_or(start)
                    } else {
                        start
                    };
                    assert!(start <= end, "{} <= {}", start, end);
                    let old_size = end - start;
                    let new_size = if start == end { 1 } else { 0 };
                    current_size_change += new_size as i8 - old_size as i8;
                    assert!(start <= d.src_size);
                    assert!(start + old_size <= d.src_size);
                    tmp_patches.push(TestPiece {
                        pos: start,
                        old_size,
                        new_size,
                    });
                }

                tmp_patches.shuffle(&mut rng);

                let mut change_budget = size_change - current_size_change;

                if change_budget >= 0 {
                    for p in tmp_patches.iter_mut() {
                        if change_budget > 0 {
                            let extra: i8 = rng.random_range(0..change_budget);
                            p.new_size += extra as u8;
                            change_budget -= extra;
                        }
                    }
                } else {
                    tmp_patches.retain(|p| {
                        if p.old_size > 0 || change_budget >= 0 {
                            true
                        } else {
                            change_budget += p.new_size as i8;
                            false
                        }
                    });
                    if tmp_patches.is_empty() {
                        if change_budget <= -(src_size as i8) {
                            change_budget = -(src_size as i8) + 1
                        }
                        let max_pos =
                            (src_size as i8 + change_budget.min(-1)) as u8;
                        let pos = rng.random_range(0..max_pos + 1);
                        tmp_patches.push(if change_budget >= 0 {
                            TestPiece { pos, old_size: 1, new_size: 1 }
                        } else {
                            TestPiece {
                                pos,
                                old_size: (-change_budget as u8),
                                new_size: 0,
                            }
                        });
                    }
                    if change_budget < 0 {
                        change_budget = 0;
                        d.dst_size = (d.dst_size as i8 - change_budget) as u8;
                    }
                }

                assert!(!tmp_patches.is_empty());
                tmp_patches.sort_by(|a, b| a.pos.cmp(&b.pos));
                for p in tmp_patches.into_iter() {
                    d.pieces.push(p);
                }
                assert!(!d.pieces.is_empty());
                if change_budget > 0 {
                    let p: &mut TestPiece =
                        d.pieces[..].choose_mut(&mut rng).unwrap();
                    p.new_size += change_budget as u8;
                    change_budget = 0
                }
                assert_eq!(change_budget, 0);
                src_size = d.dst_size;
                assert!(src_size <= 10, "{}", src_size);
                assert!(1 <= src_size, "{}", src_size);
                chain.deltas.push(d);
            }
            chain
        }
        fn full_text(&self) -> Vec<u8> {
            assert!(self.initial_size <= 10);
            let mut text = vec![];
            for i in 0..self.initial_size {
                text.push(i);
            }
            text
        }

        /// Return all deltas in their binary serialization
        fn deltas(&self) -> Vec<Vec<u8>> {
            let mut pieces = vec![];
            for (idx, d) in self.deltas.iter().enumerate() {
                let mut data = PatchDataBuilder::new();
                let idx = (idx + 1) as u8;
                let new_data = [
                    (idx * 10),
                    (idx * 10) + 1,
                    (idx * 10) + 2,
                    (idx * 10) + 3,
                    (idx * 10) + 4,
                    (idx * 10) + 5,
                    (idx * 10) + 6,
                    (idx * 10) + 7,
                    (idx * 10) + 8,
                    (idx * 10) + 9,
                ];
                let mut cursor: usize = 0;
                for p in &d.pieces {
                    let start = p.pos;
                    let end = p.pos + p.old_size;
                    let cursor_end = cursor + p.new_size as usize;
                    assert!(cursor_end <= 10);
                    let new = &new_data[cursor..cursor_end];
                    data.replace(start as usize, end as usize, new);
                    cursor = cursor_end;
                }
                pieces.push(data.data);
            }
            pieces
        }

        /// return the expected final Full-Text from applying this delta Chain
        fn expected(&self) -> Vec<u8> {
            let mut content = self.full_text();
            for d in self.deltas() {
                let patch = Delta::new(&d).unwrap();
                let mut buffer = CoreRevisionBuffer::new();
                patch.apply(&mut buffer, &content);
                content = buffer.finish();
            }
            content
        }

        /// return a copy of this TestChain without the tip most patch.
        fn sub_chain(&self) -> Self {
            let mut other = self.clone();
            other.deltas.pop();
            other
        }

        /// return the result of apply this chain
        ///
        /// (using the iterator approach)
        fn apply_result(&self) -> Vec<u8> {
            let full_text = self.full_text();
            let deltas = self.deltas();
            apply_chain(&full_text, &deltas, self.final_size()).unwrap()
        }

        fn eprint(&self) {
            eprintln!("TestChain [");
            eprintln!("    base  {}", self.initial_size);
            for d in &self.deltas {
                eprintln!("    delta {} -> {}", d.src_size, d.dst_size);
                for p in &d.pieces {
                    eprintln!(
                        "                # {} -{} +{} ~> {}",
                        p.pos,
                        p.old_size,
                        p.new_size,
                        p.new_size as i8 - p.old_size as i8,
                    )
                }
            }
            eprintln!("]");
        }

        /// the expected size of final content
        fn final_size(&self) -> u32 {
            match &self.deltas[..] {
                [] => self.initial_size,
                [.., last] => last.dst_size,
            }
            .into()
        }
    }

    impl Ord for TestChain {
        /// simpler chain are "smaller" than the more complex one
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            if self.deltas.len() != other.deltas.len() {
                self.deltas.len().cmp(&other.deltas.len())
            } else {
                let local_patch_count: usize =
                    self.deltas.iter().map(|d| d.pieces.len()).sum();
                let other_patch_count: usize =
                    other.deltas.iter().map(|d| d.pieces.len()).sum();
                local_patch_count.cmp(&other_patch_count)
            }
        }
    }

    struct PatchDataBuilder {
        data: Vec<u8>,
    }

    impl PatchDataBuilder {
        pub fn new() -> Self {
            Self { data: vec![] }
        }

        pub fn replace(
            &mut self,
            start: usize,
            end: usize,
            data: &[u8],
        ) -> &mut Self {
            assert!(start <= end);
            self.data.extend(&(start as i32).to_be_bytes());
            self.data.extend(&(end as i32).to_be_bytes());
            self.data.extend(&(data.len() as i32).to_be_bytes());
            self.data.extend(data.iter());
            self
        }
    }

    #[test]
    fn test_ends_before() {
        let chain = TestChain::new(3, &[&[(0, 1, 2)], &[(2, 2, 3)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![10u8, 11, 20, 21, 22]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_starts_after() {
        let chain = TestChain::new(3, &[&[(0, 1, 1)], &[(1, 1, 2)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![10u8, 20, 21, 2]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_overridden() {
        let chain = TestChain::new(3, &[&[(1, 1, 2)], &[(1, 3, 3)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![0u8, 20, 21, 22]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_right_most_part_is_overridden() {
        let chain = TestChain::new(3, &[&[(0, 1, 2)], &[(1, 3, 3)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![10u8, 20, 21, 22]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_left_most_part_is_overridden() {
        let chain = TestChain::new(3, &[&[(1, 2, 3)], &[(0, 2, 2)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![20u8, 21, 11, 12]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_mid_is_overridden() {
        let chain = TestChain::new(3, &[&[(0, 3, 4)], &[(1, 2, 2)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![10u8, 20, 21, 13]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_simple_interleaved() {
        let chain = TestChain::new(3, &[&[(1, 1, 2), (3, 0, 1)]]);

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![0u8, 10, 11, 2, 12]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_stacking_3_patches() {
        let chain = TestChain::new(
            3,
            &[
                &[(1, 1, 2), (3, 0, 1)],
                &[(0, 2, 0), (3, 1, 2)],
                &[(0, 0, 1), (1, 1, 2)],
            ],
        );

        // test that the testing tool generated what we want
        //
        // This is a way to sanity check the testing tool.
        let expected = chain.expected();
        assert_eq!(expected, vec![30u8, 11, 31, 32, 21, 12]);

        let result = chain.apply_result();
        assert_eq!(result, expected);
    }

    const PATCH_COUNT: usize = 18;

    #[test]
    fn test_append_multiple_time() {
        // we don't use the TestChain here because we build content longer than
        // 10 bytes
        let data = vec![0u8, 1, 2, 3, 4];
        let mut expected = vec![];
        expected.extend_from_slice(&data);

        let mut patch_data = vec![];
        for idx in 0..PATCH_COUNT {
            let offset = 5 * (1 + idx);
            let v = 10u8 * (1 + idx as u8);
            let mut p = PatchDataBuilder::new();
            let data = [v, v + 1, v + 2, v + 3, v + 4];
            p.replace(offset, offset, &data);
            patch_data.push(p);
            expected.extend_from_slice(&data);
        }

        let deltas: Vec<_> = patch_data.into_iter().map(|d| d.data).collect();
        let result =
            apply_chain(&data, &deltas, u_u32(expected.len())).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_insert_multiple_time() {
        // we don't use the TestChain here because we build content longer than
        // 10 bytes
        let data = vec![0u8, 1, 2, 3, 4];
        let mut expected = vec![];
        expected.extend_from_slice(&data);

        let mut patch_data = vec![];
        for idx in 0..PATCH_COUNT {
            let v = 10u8 * (1 + idx as u8);
            let mut p = PatchDataBuilder::new();
            let data = [v, v + 1, v + 2, v + 3, v + 4];
            p.replace(0, 0, &data);
            patch_data.push(p);
            let mut new_expected = vec![];
            new_expected.extend_from_slice(&data);
            new_expected.extend_from_slice(&expected);
            expected = new_expected;
        }

        let deltas: Vec<_> = patch_data.into_iter().map(|d| d.data).collect();
        let result =
            apply_chain(&data, &deltas, u_u32(expected.len())).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_interleaved_append_multiple_time() {
        // we don't use the TestChain here because we build content longer than
        // 10 bytes
        let data = vec![0u8, 1, 2, 3, 4];

        let mut expected = vec![];
        for n in 0..5 {
            for idx in 0..(PATCH_COUNT + 1) {
                let v = (n + (10 * idx)) as u8;
                expected.push(v);
            }
        }

        let mut patch_data = vec![];
        for idx in 1..PATCH_COUNT + 1 {
            let mut p = PatchDataBuilder::new();
            let block_size = idx;
            let v = 10u8 * idx as u8;
            for n in 0..5 {
                let offset = block_size * (n + 1);
                p.replace(offset, offset, &[v + (n as u8)]);
            }
            patch_data.push(p);
        }

        let deltas: Vec<_> = patch_data.into_iter().map(|d| d.data).collect();
        let result =
            apply_chain(&data, &deltas, u_u32(expected.len())).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn test_interleaved_insert_multiple_time() {
        // we don't use the TestChain here because we build content longer than
        // 10 bytes
        let data = vec![0u8, 1, 2, 3, 4];

        let mut expected = vec![];
        for n in 0..5 {
            for idx in (0..(PATCH_COUNT + 1)).rev() {
                let v = (n + (10 * idx)) as u8;
                expected.push(v);
            }
        }

        let mut patch_data = vec![];
        for idx in 0..PATCH_COUNT {
            let mut p = PatchDataBuilder::new();
            let block_size = 1 + idx;
            let v = 10u8 * (1 + idx as u8);
            for n in 0..5 {
                let offset = block_size * n;
                p.replace(offset, offset, &[v + (n as u8)]);
            }
            patch_data.push(p);
        }

        let deltas: Vec<_> = patch_data.into_iter().map(|d| d.data).collect();
        let result =
            apply_chain(&data, &deltas, u_u32(expected.len())).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    /// complexe case reduced from a real life failure
    fn test_complex_01() {
        // we don't use the TestChain here because we build content longer than
        // 10 bytes
        let data = vec![0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut patch_data = vec![];

        // insert 10 more bytes (20 total)
        let mut p = PatchDataBuilder::new();
        p.replace(5, 5, &[10u8, 11, 12, 13, 14, 15, 16, 17, 18, 19]);
        patch_data.push(p);

        // empty patch
        let p = PatchDataBuilder::new();
        patch_data.push(p);

        // append 5 more bytes (25 total)
        let mut p = PatchDataBuilder::new();
        p.replace(20, 20, &[20u8, 21, 22, 23, 24]);
        patch_data.push(p);

        // insert 5 more bytes (30 total)
        let mut p = PatchDataBuilder::new();
        p.replace(0, 0, &[30u8, 31, 32, 33, 34]);
        patch_data.push(p);

        // alter a small section, dropping 2 bytes (28 total)
        let mut p = PatchDataBuilder::new();
        p.replace(7, 13, &[40u8, 41, 42, 43]);
        patch_data.push(p);

        // alter the end of this section same amount of bytes (28 total)
        let mut p = PatchDataBuilder::new();
        p.replace(9, 11, &[50u8, 51]);
        patch_data.push(p);

        // empty patch
        let p = PatchDataBuilder::new();
        patch_data.push(p);

        // empty patch
        let p = PatchDataBuilder::new();
        patch_data.push(p);

        // insert 5 more bytes somewhere (33 total)
        let mut p = PatchDataBuilder::new();
        p.replace(12, 12, &[60u8, 61, 62, 63, 64]);
        patch_data.push(p);

        // alter the same section again (33 total)
        let mut p = PatchDataBuilder::new();
        p.replace(9, 11, &[70u8, 71]);
        patch_data.push(p);

        // insert more data (38 total)
        let mut p = PatchDataBuilder::new();
        p.replace(20, 20, &[80u8, 81, 82, 83, 84]);
        patch_data.push(p);

        // alter the same section again (38 total)
        let mut p = PatchDataBuilder::new();
        p.replace(9, 11, &[90u8, 91]);
        patch_data.push(p);

        // insert more data close to the end (43 total)
        let mut p = PatchDataBuilder::new();
        p.replace(27, 27, &[100u8, 101, 102, 103, 104]);
        patch_data.push(p);

        // delete the end (38 total)
        let mut p = PatchDataBuilder::new();
        p.replace(38, 43, &[]);
        patch_data.push(p);

        // insert new thing before the end part
        let mut p = PatchDataBuilder::new();
        p.replace(33, 33, &[110u8, 111, 112, 113, 114]);
        patch_data.push(p);

        let expected = &[
            30u8, 31, 32, 33, 34, 0, 1, 40, 41, 90, 91, 13, 60, 61, 62, 63, 64,
            14, 15, 16, 80, 81, 82, 83, 84, 17, 18, 100, 101, 102, 103, 104,
            19, 110, 111, 112, 113, 114, 5, 6, 7, 8, 9,
        ];

        let deltas: Vec<_> = patch_data.into_iter().map(|d| d.data).collect();
        let result =
            apply_chain(&data, &deltas, u_u32(expected.len())).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    /// from a generated case
    fn test_complex_02() {
        let chain = TestChain::new(
            6,
            &[
                &[(4, 1, 0), (6, 0, 1)],
                &[(1, 4, 7)],
                &[(4, 0, 1)],
                &[(0, 1, 0)],
                &[(2, 0, 3), (7, 1, 0)],
            ],
        );

        let result = chain.apply_result();
        let expected = chain.expected();
        assert_eq!(result, expected);
    }

    #[test]
    /// from a generated case
    fn test_complex_03() {
        let chain = TestChain::new(
            6,
            &[
                &[(2, 3, 1), (6, 0, 2)],
                &[(4, 1, 0), (6, 0, 1)],
                &[(1, 3, 0)],
                &[(1, 2, 5)],
                &[(1, 4, 7)],
                &[(4, 0, 1)],
                &[(0, 1, 0)],
                &[(2, 0, 3), (7, 1, 0)],
            ],
        );

        let result = chain.apply_result();
        let expected = chain.expected();
        assert_eq!(result, expected);
    }

    #[test]
    /// from a generated case
    fn test_complex_04() {
        let chain = TestChain::new(
            5,
            &[
                &[(1, 2, 0)],
                &[(0, 3, 1)],
                &[(0, 1, 1)],
                &[(0, 0, 1), (1, 0, 2)],
                &[(0, 2, 0), (3, 0, 5)],
                &[(5, 1, 0)],
            ],
        );

        let result = chain.apply_result();
        let expected = chain.expected();
        assert_eq!(result, expected);
    }

    #[test]
    /// some automatically generated test
    ///
    /// You should probably use proptest for that, but that is a good start
    fn test_generated() {
        let mut test_chains = vec![];
        for seed in 0..1024 {
            test_chains.push(TestChain::random(seed));
        }

        // try the simplest case first
        test_chains.sort();

        for chain in test_chains.into_iter() {
            let result = chain.apply_result();
            let expected = chain.expected();

            // if we get a bad result, we shorten it to the smallest chain that
            // still fails.
            if result != expected {
                let mut last_bad_chain = chain.clone();
                let mut current_chain = chain.clone();
                while !current_chain.deltas.is_empty() {
                    current_chain = last_bad_chain.sub_chain();
                    let sub_result = chain.apply_result();
                    let sub_expected = chain.expected();
                    if sub_result == sub_expected {
                        break;
                    }
                    last_bad_chain = current_chain.clone();
                }
                last_bad_chain.eprint();
                assert_eq!(
                    last_bad_chain.apply_result(),
                    last_bad_chain.expected(),
                    "{:?}",
                    last_bad_chain,
                );
            }
        }
    }

    /// Coverage of what [`Delta::combine`] does to [`SrcToken`] ownership.
    ///
    /// The combined delta turns `base` into the text produced by `high`.
    /// The ownership of that transformation is defined as:
    ///
    /// - additions of bytes are owned by the delta that inserted them
    /// - removals of bytes are owned by the delta that removed them
    ///
    /// The following test cases systematically check that `combine`
    /// preserves ownership, combining multiple dimensions to produce
    /// variants covering all identified cases.
    ///
    /// # Tested Dimensions
    ///
    /// We test the combination of two deltas. The low delta always has
    /// three edits; the high delta has between 1 and 3 edits.
    ///
    /// The cases can be described along three dimensions.
    ///
    /// ## [A] Layout of the low Delta
    ///
    /// Is there any content in `base` before the start, and after the end,
    /// of the low delta?
    ///
    /// | file start → | no | yes |
    /// | file end ↓   |    |     |
    /// |--------------|----|-----|
    /// | no           | A1 | A2  |
    /// | yes          | A3 | A4  |
    ///
    /// Untouched bytes always separate two consecutive edits of `low`: a
    /// diff never produces adjacent edits, they would be a single one. The
    /// distinct src of each `low` edit only serves to tell them apart.
    ///
    /// ## [B] Position of a `high` edit relative to a `low` edit
    ///
    /// In the text produced by `low`, the bytes inserted by its three
    /// edits form the spans L1, L2 and L3 (a span is a point when the
    /// edit only deleted). A `high` edit starts and ends at one of these
    /// positions, numbered in text order:
    ///
    /// 1. before L1: in the untouched bytes starting the file;
    /// 2. start of L1: right before its first byte;
    /// 3. inside L1: strictly between its first and last bytes;
    /// 4. end of L1: right after its last byte;
    /// 5. between L1 and L2: in the untouched bytes separating them;
    /// 6. start of L2;
    /// 7. inside L2;
    /// 8. end of L2;
    /// 9. between L2 and L3;
    /// 10. start of L3;
    /// 11. inside L3;
    /// 12. end of L3;
    /// 13. after L3: in the untouched bytes ending the file.
    ///
    /// The value of this dimension for a `high` edit is its pair of
    /// positions, `start-end`, e.g. `4-7` for an edit going from the end of
    /// L1 to inside L2. A deleted span is a point, addressed by its start
    /// position only.
    ///
    /// ## [C] Operation of an Edit
    ///
    /// a. delete some bytes;
    /// b. replace some bytes (with less bytes);
    /// c. replace some bytes (with as many bytes);
    /// d. replace some bytes (with more bytes);
    /// e. insert some bytes (where is a matter of [B]).
    ///
    /// # Case encoding
    ///
    /// Each case can now be encoded in the following form:
    ///
    /// ```text
    /// ACCC_CB-B_CB-B_CB-B
    /// ```
    ///
    /// - the A value is global;
    /// - the first group of three C values matches the low delta;
    /// - each `CB-B` group matches one high edit (their number may vary).
    ///
    /// For instance `1ccc_a4-6`: `low` replaces three spans in place, with
    /// no untouched bytes at either end of the file, and `high` deletes
    /// from the end of L1 to the start of L2.
    mod combine_cases {
        use super::*;

        /// The [C] operation of an edit.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Operation {
            Delete,
            ReplaceLess,
            ReplaceSame,
            ReplaceMore,
            Insert,
        }
        use Operation::*;

        /// A `high` edit: its operation and its [B] positions.
        #[derive(Debug, PartialEq, Eq)]
        struct HighEdit {
            operation: Operation,
            start: usize,
            end: usize,
        }

        /// A case of the matrix.
        #[derive(Debug, PartialEq, Eq)]
        struct Case {
            /// The [A] layout, 1 to 4.
            layout: usize,
            /// The operation of the three `low` edits.
            low: [Operation; 3],
            high: Vec<HighEdit>,
        }

        impl Case {
            /// Decode `ACCC_CB-B_CB-B_CB-B`.
            fn parse(code: &str) -> Case {
                let context = |what: &str| format!("{what} in {code:?}");
                let operation = |letter: u8| {
                    Operation::from_letter(letter)
                        .unwrap_or_else(|| panic!("{}", context("bad C")))
                };
                let position = |number: &str| {
                    let position: usize = number
                        .parse()
                        .unwrap_or_else(|_| panic!("{}", context("bad B")));
                    assert!(
                        (1..=13).contains(&position),
                        "{}",
                        context("B is 1 to 13")
                    );
                    position
                };

                let mut groups = code.split('_');
                let head = groups.next().unwrap_or_default().as_bytes();
                assert_eq!(head.len(), 4, "{}", context("expected ACCC"));
                let layout = usize::from(head[0].wrapping_sub(b'0'));
                assert!((1..=4).contains(&layout), "{}", context("bad A"));
                let low = [
                    operation(head[1]),
                    operation(head[2]),
                    operation(head[3]),
                ];
                let high: Vec<HighEdit> = groups
                    .map(|group| {
                        let (letter, positions) = group.split_at(1);
                        let (start, end) =
                            positions.split_once('-').unwrap_or_else(|| {
                                panic!("{}", context("expected CB-B"))
                            });
                        HighEdit {
                            operation: operation(letter.as_bytes()[0]),
                            start: position(start),
                            end: position(end),
                        }
                    })
                    .collect();
                // with no `high` edit, there is nothing to combine
                assert!(!high.is_empty(), "{}", context("expected a CB-B"));
                Case { layout, low, high }
            }

            /// The encoding of this case.
            fn to_code(&self) -> String {
                let mut code = self.layout.to_string();
                code.extend(self.low.iter().map(|op| op.to_letter()));
                for edit in &self.high {
                    code.push_str(&format!(
                        "_{}{}-{}",
                        edit.operation.to_letter(),
                        edit.start,
                        edit.end
                    ));
                }
                code
            }
        }

        /// A [`RichEdit`] owning the data it inserts.
        ///
        /// Positions are `u32`, as in a real edit, not the handier `usize`:
        /// computing in the same type as the code catches more bugs.
        #[derive(Debug)]
        struct TestEdit {
            start: u32,
            end: u32,
            data: Vec<u8>,
            src: SrcToken,
            /// Where `data` starts in the data of its delta.
            ///
            /// (Not verified yet, but useful to better map to the Edit and
            /// will be verified later)
            data_pos: u32,
        }

        /// Equality ignores `data_pos`: the tests do not check how `combine`
        /// carries it.
        impl PartialEq for TestEdit {
            fn eq(&self, other: &Self) -> bool {
                let TestEdit { start, end, data, src, data_pos: _ } = self;
                (start, end, data, src)
                    == (&other.start, &other.end, &other.data, &other.src)
            }
        }
        impl Eq for TestEdit {}

        impl TestEdit {
            fn new(
                src: SrcToken,
                start: usize,
                end: usize,
                data: impl Into<Vec<u8>>,
            ) -> Self {
                let (start, end) = (u_u32(start), u_u32(end));
                TestEdit { start, end, data: data.into(), src, data_pos: 0 }
            }

            fn to_rich(&self) -> RichEdit<'_> {
                let TestEdit { start, end, data, src, data_pos } = self;
                RichEdit::new_rich(*src, *start, *end, *data_pos, data)
            }

            fn from_rich(edit: &RichEdit) -> Self {
                let (start, end) = (u32_u(edit.start()), u32_u(edit.end()));
                TestEdit::new(edit.src(), start, end, edit.data())
            }
        }

        /// Build a [`Delta`] from edits.
        fn to_delta(edits: &[TestEdit]) -> Delta<'_, RichEdit<'_>> {
            let chunks = edits.iter().map(TestEdit::to_rich).collect();
            Delta { chunks, phantom: std::marker::PhantomData }
        }

        /// Apply edits to `text`.
        fn apply(edits: &[TestEdit], text: &[u8]) -> Vec<u8> {
            // the size is only a capacity hint
            to_delta(edits).as_applied(text, 0, u_u32(text.len()))
        }

        /// Rebuild edits in a canonical form: between two kept bytes,
        /// deletions first, in `base` order, then insertions, in text order.
        ///
        /// Deltas meaning the same thing can differ in their edits:
        /// `combine` may split an edit of `low` in two around an edit of
        /// `high`, and the order of an insertion and an adjacent deletion
        /// carries no information. Normalized, they compare equal.
        fn normalize(edits: &[TestEdit]) -> Vec<TestEdit> {
            // fuse an edit with the previous one when they have the same
            // src and are contiguous
            fn push(edits: &mut Vec<TestEdit>, edit: TestEdit) {
                match edits.last_mut() {
                    Some(last)
                        if last.src == edit.src
                            && last.end == edit.start
                            && (last.data.is_empty()
                                || edit.start == edit.end) =>
                    {
                        last.end = edit.end;
                        last.data.extend(edit.data);
                    }
                    _ => edits.push(edit),
                }
            }

            assert!(
                edits.iter().all(|edit| edit.start <= edit.end)
                    && edits.is_sorted_by(|a, b| a.end <= b.start),
                "unordered edits"
            );
            let mut normalized = vec![];
            // runs of adjacent edits, with no kept byte between them
            for run in edits.chunk_by(|a, b| a.end == b.start) {
                let run_end =
                    u32_u(run.last().expect("chunks are never empty").end);
                for TestEdit { start, end, src, .. } in run {
                    if start < end {
                        let (start, end) = (u32_u(*start), u32_u(*end));
                        let edit = TestEdit::new(*src, start, end, b"");
                        push(&mut normalized, edit);
                    }
                }
                for TestEdit { data, src, .. } in run {
                    if !data.is_empty() {
                        let data = data.clone();
                        let edit = TestEdit::new(*src, run_end, run_end, data);
                        push(&mut normalized, edit);
                    }
                }
            }
            normalized
        }

        /// Length of the spans inserted by `low`, of the untouched segments
        /// and of the bytes a `low` edit replaces in place: room for six
        /// distinct `high` boundaries strictly inside any of them.
        const SPAN: usize = 7;

        /// The src of the first `high` edit, the next ones following. The
        /// value is arbitrary, picked far from those of `low` (1 to 3).
        const HIGH_SRC: SrcToken = 24;

        impl Operation {
            /// Lengths of the bytes a `low` edit replaces and inserts.
            fn low_lengths(self) -> (usize, usize) {
                match self {
                    Delete => (SPAN, 0),
                    ReplaceLess => (SPAN + 1, SPAN),
                    ReplaceSame => (SPAN, SPAN),
                    ReplaceMore => (SPAN - 1, SPAN),
                    Insert => (0, SPAN),
                }
            }

            /// Length of the bytes a `high` edit inserts in place of
            /// `replaced` bytes.
            fn high_inserted(self, replaced: usize) -> usize {
                match self {
                    Delete => 0,
                    ReplaceLess => {
                        // replacing a single byte with less is deleting it:
                        // such a case is not a Replace, but a Delete. creating
                        // it would duplicate its `Delete` variant
                        assert!(replaced > 1, "replacing one byte with less");
                        replaced - 1
                    }
                    ReplaceSame => replaced,
                    ReplaceMore => replaced + 1,
                    Insert => 1,
                }
            }

            fn from_letter(letter: u8) -> Option<Self> {
                match letter {
                    b'a' => Some(Delete),
                    b'b' => Some(ReplaceLess),
                    b'c' => Some(ReplaceSame),
                    b'd' => Some(ReplaceMore),
                    b'e' => Some(Insert),
                    _ => None,
                }
            }

            fn to_letter(self) -> char {
                match self {
                    Delete => 'a',
                    ReplaceLess => 'b',
                    ReplaceSame => 'c',
                    ReplaceMore => 'd',
                    Insert => 'e',
                }
            }
        }

        /// The texts and edits of a case.
        ///
        /// The bytes of `base` are `abcdefg…`, restarted at each segment; the
        /// bytes inserted by `low` repeat the letter of their src (`A`, `B`,
        /// `C`), those inserted by `high` a digit per edit (`1`, `2`, `3`).
        #[derive(Debug, PartialEq, Eq)]
        struct Scenario {
            base: Vec<u8>,
            low: Vec<TestEdit>,
            high: Vec<TestEdit>,
        }

        impl Scenario {
            fn build(case: &Case) -> Scenario {
                let base_bytes = |count: usize| -> Vec<u8> {
                    (0..count).map(|idx| b'a' + (idx % 26) as u8).collect()
                };
                // the untouched bytes starting and ending the file, per [A]
                let (prefix, suffix) = match case.layout {
                    1 => (0, 0),
                    2 => (SPAN, 0),
                    3 => (0, SPAN),
                    4 => (SPAN, SPAN),
                    layout => panic!("bad [A] layout {layout}"),
                };

                // `base` and the edits of `low`, tracking the offset of
                // each [B] position in the text `low` produces, as (start,
                // length): a point has length 0. `produced` is the length
                // of that text so far.
                let mut base = base_bytes(prefix);
                let mut low = vec![];
                let mut positions = vec![(0, base.len())];
                let mut produced = base.len();
                // where the data of the next edit starts in that of `low`
                let mut data_pos = 0;
                for (idx, operation) in case.low.iter().enumerate() {
                    if idx > 0 {
                        positions.push((produced, SPAN));
                        base.extend(base_bytes(SPAN));
                        produced += SPAN;
                    }
                    let (replaced, inserted) = operation.low_lengths();
                    let start = base.len();
                    base.extend(base_bytes(replaced));
                    let data = vec![b'A' + idx as u8; inserted];
                    let src = u_u32(idx + 1);
                    low.push(TestEdit {
                        data_pos,
                        ..TestEdit::new(src, start, base.len(), data)
                    });
                    data_pos += u_u32(inserted);
                    positions.push((produced, 0));
                    positions.push((produced, inserted));
                    produced += inserted;
                    positions.push((produced, 0));
                }
                positions.push((produced, suffix));
                base.extend(base_bytes(suffix));

                // The edits of `high`: a point position is its offset,
                // successive boundaries inside a segment get successive
                // offsets, strictly inside it.
                let mut next_inside: Vec<usize> =
                    positions.iter().map(|&(start, _)| start + 1).collect();
                let mut offset_at = |position: usize| {
                    let (start, length) = positions[position - 1];
                    if length == 0 {
                        return start;
                    }
                    let offset = next_inside[position - 1];
                    assert!(
                        offset < start + length,
                        "too many `high` boundaries at position {position}"
                    );
                    next_inside[position - 1] += 1;
                    offset
                };
                let mut high = vec![];
                let mut previous_end = None;
                // where the data of the next edit starts in that of `high`
                let mut data_pos = 0;
                for (idx, edit) in case.high.iter().enumerate() {
                    let start = offset_at(edit.start);
                    let end = if edit.operation == Insert {
                        assert_eq!(
                            edit.start, edit.end,
                            "`high` edit {idx}: an insertion has one position"
                        );
                        start
                    } else {
                        offset_at(edit.end)
                    };
                    assert!(
                        start < end || edit.operation == Insert,
                        "`high` edit {idx} covers nothing"
                    );
                    assert!(
                        previous_end.is_none_or(|previous| previous < start),
                        "`high` edits {} and {idx} are not separated",
                        idx.saturating_sub(1)
                    );
                    previous_end = Some(end);
                    let inserted = edit.operation.high_inserted(end - start);
                    let data = vec![b'1' + idx as u8; inserted];
                    let src = HIGH_SRC + u_u32(idx);
                    high.push(TestEdit {
                        data_pos,
                        ..TestEdit::new(src, start, end, data)
                    });
                    data_pos += u_u32(inserted);
                }
                Scenario { base, low, high }
            }

            /// The edits an ownership-preserving `combine` returns for this
            /// scenario, one byte per edit: they only compare equal to the
            /// combined delta once both are normalized.
            ///
            /// Each byte of `base` is:
            ///
            /// - kept, if neither delta deletes it;
            /// - deleted by `low`, if `low` deletes it;
            /// - deleted by `high`, if `high` deletes it.
            ///
            /// Each byte of the final text that is not from `base` is:
            ///
            /// - inserted by `high`, if `high` inserted it;
            /// - inserted by `low`, otherwise.
            ///
            /// Bytes inserted by `low` and deleted by `high` are in neither
            /// text and leave no trace.
            fn expected(&self) -> Vec<TestEdit> {
                let Scenario { base, low, high } = self;

                // what `high` does at each offset of the text `low` produces
                let produced = apply(low, base).len();
                let mut deleted_by = vec![None; produced];
                let mut inserted_before: Vec<Vec<(SrcToken, u8)>> =
                    vec![vec![]; produced + 1];
                for TestEdit { start, end, data, src, .. } in high {
                    deleted_by[u32_u(*start)..u32_u(*end)].fill(Some(*src));
                    inserted_before[u32_u(*end)]
                        .extend(data.iter().map(|&byte| (*src, byte)));
                }

                // walk the text `low` produces, one byte at a time: a byte
                // of `base` that `low` kept, or a byte `low` inserted. Its
                // edits go at `pos` in `base`: on the byte itself, or after
                // the bytes `low` replaced.
                let mut edits = vec![];
                let mut offset = 0;
                let mut step =
                    |edits: &mut Vec<TestEdit>,
                     pos: usize,
                     low_inserted: Option<(SrcToken, u8)>| {
                        for (src, byte) in inserted_before[offset].drain(..) {
                            edits.push(TestEdit::new(src, pos, pos, [byte]));
                        }
                        match (deleted_by[offset], low_inserted) {
                            (Some(src), None) => edits.push(TestEdit::new(
                                src,
                                pos,
                                pos + 1,
                                b"",
                            )),
                            (None, Some((src, byte))) => {
                                edits.push(TestEdit::new(src, pos, pos, [byte]))
                            }
                            // kept, or inserted by `low` and deleted by `high`
                            _ => {}
                        }
                        offset += 1;
                    };
                let mut base_pos = 0;
                for TestEdit { start, end, data, src, .. } in low {
                    while base_pos < u32_u(*start) {
                        step(&mut edits, base_pos, None);
                        base_pos += 1;
                    }
                    for pos in u32_u(*start)..u32_u(*end) {
                        edits.push(TestEdit::new(*src, pos, pos + 1, b""));
                    }
                    base_pos = u32_u(*end);
                    for &byte in data {
                        step(&mut edits, base_pos, Some((*src, byte)));
                    }
                }
                while base_pos < base.len() {
                    step(&mut edits, base_pos, None);
                    base_pos += 1;
                }
                for (src, byte) in inserted_before[produced].drain(..) {
                    edits.push(TestEdit::new(src, base_pos, base_pos, [byte]));
                }
                edits
            }
        }

        /// Combine two deltas with [`Delta::combine`] and return the edits.
        fn combine(low: &[TestEdit], high: &[TestEdit]) -> Vec<TestEdit> {
            let combined = to_delta(low).combine(to_delta(high));
            combined.chunks.iter().map(TestEdit::from_rich).collect()
        }

        /// Run a case through [`Delta::combine`]:
        ///
        /// 1. build the scenario of the case: `base` and the two deltas;
        /// 2. apply `low` to `base`, then `high` to the result: this is the
        ///    expected final text;
        /// 3. combine the two deltas and apply the result to `base`: it must
        ///    produce that text;
        /// 4. the edits of the combined delta must be the expected ones, up to
        ///    normalization: ownership is preserved.
        fn run_case(case: &Case) {
            let scenario = Scenario::build(case);
            let Scenario { base, low, high } = &scenario;

            let after_low = apply(low, base);
            let after_high = apply(high, &after_low);

            let combined = combine(low, high);
            let after_combined = apply(&combined, base);
            // the edits as they are compared: normalized
            let expected = normalize(&scenario.expected());
            let result = normalize(&combined);

            // the message of a failing case, only built on failure: a full
            // matrix runs many cases
            let report = || {
                format!(
                    "{}\n\nbase: {}\nlow:  {}\nhigh: {}\n\n\
                     expected: {}\nresult:   {}\n\n\
                     expected text: {}\nresult text:   {}",
                    case.to_code(),
                    text(base),
                    render(low, base),
                    render(high, &after_low),
                    render(&expected, base),
                    render(&result, base),
                    text(&after_high),
                    text(&after_combined),
                )
            };

            // sanity check the combine result.
            assert!(after_combined == after_high, "{}", report());

            assert!(result == expected, "{}", report());
        }

        /// A byte string as readable text, for messages.
        fn text(bytes: &[u8]) -> String {
            String::from_utf8_lossy(bytes).into_owned()
        }

        /// Write a delta as the text it applies to, with each edit in place
        /// of the bytes it replaces, as `[src#deleted>inserted]`:
        ///
        /// - `[1#abc>XY]`: src 1 replaces `abc` with `XY`;
        /// - `[1#abc>]`: src 1 deletes `abc`;
        /// - `[1#>XY]`: src 1 inserts `XY`.
        ///
        /// For instance `AAAAAAAa[24#bcdefg>]abcdefg` is a delta over the
        /// text `AAAAAAAabcdefgabcdefg`, where src 24 deletes `bcdefg`.
        fn render(edits: &[TestEdit], applied_to: &[u8]) -> String {
            let mut rendered = String::new();
            let mut pos = 0;
            for TestEdit { start, end, data, src, .. } in edits {
                let (start, end) = (u32_u(*start), u32_u(*end));
                rendered.push_str(&text(&applied_to[pos..start]));
                rendered.push_str(&format!(
                    "[{src}#{}>{}]",
                    text(&applied_to[start..end]),
                    text(data)
                ));
                pos = end;
            }
            rendered.push_str(&text(&applied_to[pos..]));
            rendered
        }

        #[test]
        fn test_scenario_build() {
            // the example of the documentation: `low` replaces three spans
            // in place, `high` deletes the untouched bytes between L1 and
            // L2
            let scenario = Scenario::build(&Case::parse("1ccc_a4-6"));
            assert_eq!(
                scenario,
                Scenario {
                    base: b"abcdefgabcdefgabcdefgabcdefgabcdefg".to_vec(),
                    low: vec![
                        TestEdit::new(1, 0, 7, b"AAAAAAA"),
                        TestEdit::new(2, 14, 21, b"BBBBBBB"),
                        TestEdit::new(3, 28, 35, b"CCCCCCC"),
                    ],
                    high: vec![TestEdit::new(24, 7, 14, b"")],
                }
            );
            let after_low = apply(&scenario.low, &scenario.base);
            assert_eq!(after_low, b"AAAAAAAabcdefgBBBBBBBabcdefgCCCCCCC");

            // positions shift with the edits of `low`: a deletion is a
            // point, an insertion sits in the text `low` produces
            let scenario = Scenario::build(&Case::parse("2aed_e7-7_b9-12"));
            assert_eq!(
                scenario.low,
                vec![
                    TestEdit::new(1, 7, 14, b""),
                    TestEdit::new(2, 21, 21, b"BBBBBBB"),
                    TestEdit::new(3, 28, 34, b"CCCCCCC"),
                ]
            );
            assert_eq!(
                scenario.high,
                vec![
                    TestEdit::new(24, 15, 15, b"1"),
                    TestEdit::new(25, 22, 35, b"222222222222"),
                ]
            );
        }

        /// Deltas meaning the same thing normalize to the same edits: a
        /// edit split in two around an insertion, and an insertion on
        /// either side of an adjacent deletion.
        #[test]
        fn test_normalize() {
            let split = [
                TestEdit::new(1, 0, 0, b"X"),
                TestEdit::new(24, 0, 0, b"Q"),
                TestEdit::new(1, 0, 1, b"Y"),
            ];
            let whole = [
                TestEdit::new(1, 0, 1, b"X"),
                TestEdit::new(24, 1, 1, b"Q"),
                TestEdit::new(1, 1, 1, b"Y"),
            ];
            assert_eq!(normalize(&split), whole);
            assert_eq!(normalize(&whole), whole);

            let before =
                [TestEdit::new(24, 0, 0, b"Q"), TestEdit::new(1, 0, 1, b"")];
            let after =
                [TestEdit::new(1, 0, 1, b""), TestEdit::new(24, 1, 1, b"Q")];
            assert_eq!(normalize(&before), after);
            assert_eq!(normalize(&after), after);
        }

        /// The example of the documentation: `low` replaces its three
        /// spans in place and `high` deletes the untouched bytes between
        /// L1 and L2 (positions 4 to 6). Nothing interacts, so the
        /// expected combination is simply the four edits.
        #[test]
        fn test_scenario_expected() {
            let case = Case::parse("1ccc_a4-6");
            assert_eq!(
                normalize(&Scenario::build(&case).expected()),
                normalize(&[
                    TestEdit::new(1, 0, 7, b"AAAAAAA"),
                    TestEdit::new(24, 7, 14, b""),
                    TestEdit::new(2, 14, 21, b"BBBBBBB"),
                    TestEdit::new(3, 28, 35, b"CCCCCCC"),
                ])
            );
        }

        /// Check the machinery on the example of the documentation: `low`
        /// replaces its three spans in place and `high` deletes the
        /// untouched bytes between L1 and L2 (positions 4 to 6). Nothing
        /// interacts, so the combined delta is simply the four edits.
        #[test]
        fn test_run_case() {
            run_case(&Case::parse("1ccc_a4-6"));
        }

        /// `high` inserts inside L1: `combine` splits the `low` edit around
        /// the insertion. Ownership is preserved, and the normalized edits
        /// match the expected ones.
        #[test]
        fn test_run_case_split_edit() {
            run_case(&Case::parse("1ccc_e3-3"));
        }

        /// Decode two encodings: the example of the documentation, and one
        /// using every part of the format (an insertion repeating its
        /// position, a two-digit position).
        #[test]
        fn test_case_parse() {
            assert_eq!(
                Case::parse("1ccc_a4-6"),
                Case {
                    layout: 1,
                    low: [ReplaceSame, ReplaceSame, ReplaceSame],
                    high: vec![HighEdit {
                        operation: Delete,
                        start: 4,
                        end: 6
                    }],
                }
            );
            assert_eq!(
                Case::parse("4abe_e7-7_b9-12"),
                Case {
                    layout: 4,
                    low: [Delete, ReplaceLess, Insert],
                    high: vec![
                        HighEdit { operation: Insert, start: 7, end: 7 },
                        HighEdit { operation: ReplaceLess, start: 9, end: 12 },
                    ],
                }
            );
            // between them, these use every operation letter
            for code in ["1ccc_a4-6", "4abe_e7-7_b9-12", "2aed_e7-7_b9-12"] {
                assert_eq!(Case::parse(code).to_code(), code);
            }
        }

        // The test cases below recreates the ones defined by Mitchell Kember in
        // https://foss.heptapod.net/mercurial/mercurial-devel/-/merge_requests/1885/diffs?commit_id=5c34f0e82e704fd42a8f63ae8becdd278f95194a

        // two lines at the start of the file, `low` touching the first

        #[test]
        /// Delete 1st, delete 2nd.
        fn test_1acc_a4_5() {
            run_case(&Case::parse("1acc_a4-5"));
        }

        #[test]
        /// Delete 1st, replace 2nd.
        fn test_1acc_c4_5() {
            run_case(&Case::parse("1acc_c4-5"));
        }

        #[test]
        /// Replace 1st, delete 2nd.
        fn test_1ccc_a4_5() {
            run_case(&Case::parse("1ccc_a4-5"));
        }

        #[test]
        /// Replace 1st, replace 2nd.
        fn test_1ccc_c4_5() {
            run_case(&Case::parse("1ccc_c4-5"));
        }

        // two lines at the start of the file, `high` touching the first

        #[test]
        #[should_panic]
        /// Delete 2nd, delete 1st.
        fn test_2acc_a1_2() {
            run_case(&Case::parse("2acc_a1-2"));
        }

        #[test]
        #[should_panic]
        /// Delete 2nd, replace 1st.
        fn test_2acc_c1_2() {
            run_case(&Case::parse("2acc_c1-2"));
        }

        #[test]
        /// Replace 2nd, delete 1st.
        fn test_2ccc_a1_2() {
            run_case(&Case::parse("2ccc_a1-2"));
        }

        #[test]
        /// Replace 2nd, replace 1st.
        fn test_2ccc_c1_2() {
            run_case(&Case::parse("2ccc_c1-2"));
        }

        // two lines in the middle of the file, `low` touching the first

        #[test]
        /// Delete 1st, delete 2nd.
        fn test_2acc_a4_5() {
            run_case(&Case::parse("2acc_a4-5"));
        }

        #[test]
        /// Delete 1st, replace 2nd.
        fn test_2acc_c4_5() {
            run_case(&Case::parse("2acc_c4-5"));
        }

        #[test]
        /// Replace 1st, delete 2nd.
        fn test_2ccc_a4_5() {
            run_case(&Case::parse("2ccc_a4-5"));
        }

        #[test]
        /// Replace 1st, replace 2nd.
        fn test_2ccc_c4_5() {
            run_case(&Case::parse("2ccc_c4-5"));
        }

        // two lines in the middle of the file, `high` touching the first

        #[test]
        #[should_panic]
        /// Delete 2nd, delete 1st.
        fn test_1cac_a5_6() {
            run_case(&Case::parse("1cac_a5-6"));
        }

        #[test]
        #[should_panic]
        /// Delete 2nd, replace 1st.
        fn test_1cac_c5_6() {
            run_case(&Case::parse("1cac_c5-6"));
        }

        #[test]
        /// Replace 2nd, delete 1st.
        fn test_1ccc_a5_6() {
            run_case(&Case::parse("1ccc_a5-6"));
        }

        #[test]
        /// Replace 2nd, replace 1st.
        fn test_1ccc_c5_6() {
            run_case(&Case::parse("1ccc_c5-6"));
        }

        // one line replaced by two

        #[test]
        /// Delete 1st, replace 2nd with two.
        fn test_1acc_d4_5() {
            run_case(&Case::parse("1acc_d4-5"));
        }

        #[test]
        #[should_panic]
        /// Delete 2nd, replace 1st with two.
        fn test_1cac_d5_6() {
            run_case(&Case::parse("1cac_d5-6"));
        }

        #[test]
        /// Replace 1st with two, delete 2nd.
        fn test_1dcc_a4_5() {
            run_case(&Case::parse("1dcc_a4-5"));
        }

        #[test]
        #[should_panic]
        /// Replace 1st with two, delete part of the replacement.
        fn test_1dcc_a3_4() {
            run_case(&Case::parse("1dcc_a3-4"));
        }

        #[test]
        /// Replace 2nd with two, delete 1st.
        fn test_1cdc_a5_6() {
            run_case(&Case::parse("1cdc_a5-6"));
        }

        #[test]
        #[should_panic]
        /// Replace 2nd with two, delete part of the replacement.
        fn test_1cdc_a6_7() {
            run_case(&Case::parse("1cdc_a6-7"));
        }

        #[test]
        /// Replace 1st with two, replace 2nd.
        fn test_1dcc_c4_5() {
            run_case(&Case::parse("1dcc_c4-5"));
        }

        #[test]
        #[should_panic]
        /// Replace 1st with two, replace part of the replacement.
        fn test_1dcc_c3_4() {
            run_case(&Case::parse("1dcc_c3-4"));
        }

        #[test]
        #[should_panic]
        /// Replace 1st with two, replace part of the replacement and 2nd.
        fn test_1dcc_c3_5() {
            run_case(&Case::parse("1dcc_c3-5"));
        }

        #[test]
        /// Replace 2nd with two, replace 1st.
        fn test_1cdc_c5_6() {
            run_case(&Case::parse("1cdc_c5-6"));
        }

        #[test]
        #[should_panic]
        /// Replace 2nd with two, replace part of the replacement.
        fn test_1cdc_c6_7() {
            run_case(&Case::parse("1cdc_c6-7"));
        }

        #[test]
        #[should_panic]
        /// Replace 2nd with two, replace 1st and part of the replacement.
        fn test_1cdc_c5_7() {
            run_case(&Case::parse("1cdc_c5-7"));
        }

        // three lines

        #[test]
        #[should_panic]
        /// Delete 1st & 3rd, delete 2nd.
        fn test_1aac_a4_6() {
            run_case(&Case::parse("1aac_a4-6"));
        }

        #[test]
        #[should_panic]
        /// Delete 1st & 3rd, replace 2nd.
        fn test_1aac_c4_6() {
            run_case(&Case::parse("1aac_c4-6"));
        }

        #[test]
        #[should_panic]
        /// Delete 2nd, delete 1st & 3rd in one edit.
        fn test_1cac_a5_9() {
            run_case(&Case::parse("1cac_a5-9"));
        }

        #[test]
        #[should_panic]
        /// Delete 2nd, replace 1st & 3rd in one edit.
        fn test_1cac_c5_9() {
            run_case(&Case::parse("1cac_c5-9"));
        }
    }

    /// [`EditTree`]-specific test cases
    ///
    /// As many exotic delta chains are used in these tests to check edge cases,
    /// a formalism is used to visualize them, in the test's docstring.
    ///
    /// The following chain, an insertion (delta-0), then two in-place
    /// updates (delta-1):
    ///     TestChain::new(10, &[
    ///         // delta-0
    ///         &[(0, 0, 1)],
    ///         // delta-1
    ///         &[(3, 2, 2), (6, 1, 1)]
    ///     ]);
    ///
    /// Has the following representation:
    ///     base      ..........
    ///               0 2  5
    ///     delta-0  +..........
    ///              0  3  6
    ///     delta-1  ...##.#....
    ///
    /// You can notice all positions at every step, are aligned with their
    /// matching position in all other delta application results.
    ///
    /// A visual cue for the "shape" of this chain, is the following, although
    /// it is not used in the tests docstrings (2 symbols = 1 position):
    ///
    ///     I   |_____________________________|
    ///         |\
    ///         | \
    ///     d0  |++|_____|-----|__|--|___________|
    ///                  |     |  |  |
    ///                  |     |  |  |
    ///     d1  |________|#####|__|##|___________|
    ///
    ///
    /// Now, a more complex chain would be the following:
    ///
    /// TestChain::new(
    ///     5,
    ///     &[
    ///         // delta-0
    ///         &[(0, 2, 2), (4, 1, 3)],
    ///         // delta-1
    ///         &[(5, 0, 1), (6, 0, 1)],
    ///         // delta-2
    ///         &[(0, 1, 1), (3, 1, 0), (5, 0, 1), (9, 0, 1)],
    ///     ],
    /// );
    ///
    ///     base     .....
    ///              0 2 4
    ///     delta-0  ##..#  + +
    ///                  4  5 6
    ///     delta-1  ..... +.+.
    ///              0  3  5  8 9
    ///     delta-2  #.. .+....+
    ///
    /// Note the gaps in various places, made to preserve alignment with
    /// matching positions in various delta application results.
    ///
    /// The visual cue gets clunkier in this case, thus it wasn't preserved:
    ///
    ///     I   |-----|_____|--|
    ///         |     |     |    \
    ///         |     |     |      \
    ///     d0  |#####|_____|##|++|++|
    ///                        |\  \\
    ///                        | \  \ \
    ///     d1  |--|_____|--|__|++|__|++|__|
    ///         |  |     | /  /|           |\
    ///         |  |     |/  / |           | \
    ///     d2  |##|_____|__|++|___________|++|
    #[cfg(feature = "edit-tree")]
    mod edit_tree {
        use super::*;

        /// Checks that two deltas are perfectly equal. [`PartialEq`] was not
        /// implemented directly on [`Delta`] to avoid confusion. Does not check
        /// fields that are specific to subtypes of [`Edit`].
        fn assert_deltas_equal<'a, P>(
            ref_delta: &Delta<'a, P>,
            other_delta: &Delta<'a, P>,
        ) where
            P: Edit<'a>,
        {
            assert_eq!(other_delta.chunks.len(), ref_delta.chunks.len());

            for i in 0..other_delta.chunks.len() {
                let ref_edit = &ref_delta.chunks[i];
                let out_edit = &other_delta.chunks[i];

                assert_eq!(ref_edit.start(), out_edit.start());
                assert_eq!(ref_edit.end(), out_edit.end());
                assert_eq!(ref_edit.data(), out_edit.data());
            }
        }

        #[test]
        /// Make sure we can round-trip a trivial edit through the [`EditTree`]
        fn test_simple_tree_to_delta() {
            let edit = RichEdit::new_rich(1, 1, 2, 0, b"");
            let tree = EditTree::block_from_edit(edit);

            let mut delta = tree.into_delta();
            assert_eq!(delta.chunks.len(), 1);

            let edit_result = delta.chunks.pop().unwrap();
            assert_eq!(edit_result.start(), 1);
            assert_eq!(edit_result.end(), 2);
            assert_eq!(edit_result.data(), b"");
        }

        #[test]
        /// Make sure that inserting a new disjoint edit at the right of an
        /// existing edit works
        ///
        /// - The edits should remain independant.
        /// - start/end of the replaced range of existing edit doesn't need to
        ///   be offsetted.
        ///
        /// XXX The current test use a single delta. So it don't actually
        /// provide a test for "outer right" insertion of edit from a
        /// lower delta.
        fn test_explicit_right_outer_insert() {
            let chain =
                TestChain::new(10, &[&[(0, 1, 1), (5, 1, 3), (7, 3, 1)]]);

            let raw_delta = &chain.deltas()[0];
            let delta = Delta::new(raw_delta).unwrap();
            let ref_delta = delta.clone();

            let mut edits = delta.chunks;

            let first_edit = edits.remove(0);
            let mut tree = EditTree::block_from_edit(first_edit);
            for edit in edits.into_iter() {
                tree.insert(edit);
            }

            let result_delta = tree.into_delta();
            assert_deltas_equal(&ref_delta, &result_delta);
        }

        #[test]
        /// Make sure a [`Delta`] survive a roundtrip through the [`EditTree`]
        ///
        /// The tested delta contains at least:
        ///
        /// - a plain replacement (same size).
        /// - an insertion
        /// - a deletion
        ///
        /// XXX we should also cover edits to a different size, in both
        /// direction.
        fn test_tree_from_and_to_delta() {
            let chain = TestChain::new(
                10,
                &[&[(0, 1, 1), (2, 2, 3), (5, 1, 1), (8, 1, 0)]],
            );

            let raw_delta = &chain.deltas()[0];
            let delta = Delta::new(raw_delta).unwrap();
            let ref_delta = delta.clone();

            let tree = EditTree::from_delta(delta);
            let result_delta = tree.into_delta();

            assert_deltas_equal(&ref_delta, &result_delta);
        }

        /// Checks that the provided delta gives the same result as the one
        /// expected from the provided [`TestChain`]
        fn assert_delta_fulltext_equals_expected_from_testchain<'a, P>(
            reference: &TestChain,
            delta: &Delta<'a, P>,
        ) where
            P: Edit<'a>,
        {
            let expected_text = reference.expected();
            let original_text = reference.full_text();
            let output_text =
                delta.as_applied(&original_text, 0, reference.final_size());

            assert_eq!(expected_text, output_text);
        }

        /// Builds an EditTree from a TestChain, and compare the result of
        /// applying its folded delta with the expected text
        fn check_chain(chain: TestChain) {
            let raw_deltas = &chain.deltas();
            let mut deltas = vec![];

            for rdelt in raw_deltas {
                deltas.push(Delta::new(rdelt).unwrap());
            }

            let mut tree = EditTree::from_delta(deltas.pop().unwrap());
            while let Some(delta) = deltas.pop() {
                tree.insert_delta(delta);
            }

            let new_delta = tree.into_delta();

            assert_delta_fulltext_equals_expected_from_testchain(
                &chain, &new_delta,
            );
        }

        #[test]
        /// Make sure that inserting a new disjoint edit at the left of an
        /// existing edit works
        ///
        /// - The edits should remain independant.
        /// - start/end of the replaced range of existing edit should be
        ///   offsetted.
        ///
        /// XXX for this kind of trivial delta without any edit merging it might
        /// be a good idea to explicitly check the exported delta
        ///
        /// XXX testing more left insert shape might be useful.
        ///
        /// - insertion (the only one we have)
        /// - deletion
        /// - replacement (nothing to offset)
        fn test_edit_tree_left_outer_insert() {
            let chain =
                TestChain::new(10, &[&[(0, 0, 1)], &[(3, 2, 2), (6, 1, 1)]]);

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit that is a strict superset and existing higher edit
        ///
        /// We can expect:
        /// - the prefix and suffix to be properly added,
        /// - the shadowed part should be dropped.
        /// - the end to be adjusted and offseted as needed.
        ///
        /// Delta chain:
        ///     base    .......    ....
        ///              1    6    7
        ///     delta-0 .######++++....
        ///                 4 6
        ///     delta-1 .... ..........
        fn test_edit_tree_insert_on_leaf_full_overlap() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(1, 6, 10)],
                    // delta-1
                    &[(4, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit in which the higher edit is inserted
        ///
        /// We can expect:
        /// - the prefix and suffix to be properly added,
        /// - no shadowed part, since higher edit is a pure insertion,
        /// - the end to be adjusted and offseted as needed.
        ///
        /// Delta chain:
        ///     base        .
        ///                 0
        ///     delta-0  + +.
        ///                1
        ///     delta-1  .+..
        fn test_edit_tree_pure_insert_in_insertion() {
            let chain = TestChain::new(
                1,
                &[
                    // delta-0
                    &[(0, 0, 2)],
                    // delta-1
                    &[(1, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit that updates and add content atop a pure insertion
        ///
        /// We can expect:
        ///  - the prefix and suffix to be properly added to the current block
        ///  - no shadowed part, since higher edit is a pure insertion
        ///  - the higher edit to be properly positioned based on the inserted
        ///    Edit's offset
        ///
        /// Delta chain:
        ///     base    ..    ...
        ///             0     2
        ///     delta-0 ##++  ...
        ///                3
        ///     delta-1 ....++...
        fn test_edit_tree_replacing_insert_in_insertion() {
            let chain = TestChain::new(
                5,
                &[
                    // delta-0
                    &[(0, 2, 4)],
                    // delta-1
                    &[(3, 0, 2)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit that overlap an higher edit from the left
        ///
        /// We can expect:
        /// - the prefix properly added,
        /// - the shadowed part should be dropped.
        /// - (there is no suffix)
        /// - the end to be offsetted as needed.
        ///
        /// Delta chain:
        ///     base    .......    ....
        ///              1    6    7
        ///     delta-0 .######++++....
        ///             0  3
        ///     delta-1    ............
        fn test_edit_tree_insert_on_leaf_left_overlap() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(1, 6, 10)],
                    // delta-1
                    &[(0, 3, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit just touching a higher edit from the left
        ///
        /// Both edits are insertions.
        /// We expect:
        ///   - the prefix to be properly added to the current block
        ///   - there's no shadowed part or suffix
        ///   - offsets to be applied properly
        ///
        /// Delta chain:
        ///     base      .
        ///               0
        ///     delta-0  +.
        ///               1
        ///     delta-1 .+.
        fn test_edit_tree_insert_on_leaf_left_touch_insert() {
            let chain = TestChain::new(
                1,
                &[
                    // delta-0
                    &[(0, 0, 1)],
                    // delta-1
                    &[(1, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit just touching a higher edit from the left
        ///
        /// We expect:
        ///   - the prefix to be properly added to the current block
        ///   - there's no shadowed part or suffix
        ///   - offsets to be applied properly
        ///
        /// Delta chain:
        ///     base    ....
        ///              1 3
        ///     delta-0 .  .
        ///                1
        ///     delta-1 .  #
        fn test_edit_tree_insert_on_leaf_left_touch() {
            let chain = TestChain::new(
                4,
                &[
                    // delta-0
                    &[(1, 2, 0)],
                    // delta-1
                    &[(1, 1, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit that overlap an higher edit from the right
        ///
        /// We can expect:
        /// - the suffix properly added,
        /// - the shadowed part should be dropped.
        /// - (there is no prefix)
        /// - the end to be offsetted as needed.
        ///
        /// Delta chain:
        ///     base    ..........
        ///              1     7
        ///     delta-0 .######...
        ///                  5   9
        ///     delta-1 .....    .
        fn test_edit_tree_insert_on_leaf_right_overlap() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(1, 6, 6)],
                    // delta-1
                    &[(5, 4, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit just touching a higher edit from the right
        ///
        /// The higher edit is a deletion, while the lower one is an insertion
        /// We expect:
        ///  - the suffix to be properly added to the current block
        ///  - no shadowed part, no prefix
        ///  - offsets to be applied properly
        ///
        /// Delta chain:
        ///     base    .
        ///              1
        ///     delta-0 .+
        ///             0
        ///     delta-1  .
        fn test_edit_tree_insert_on_leaf_right_touch_insert() {
            let chain = TestChain::new(
                1,
                &[
                    // delta-0
                    &[(1, 0, 1)],
                    // delta-1
                    &[(0, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit just touching a higher edit from the right.
        ///
        /// Both edits are deletions.
        /// We expect:
        ///  - the suffix to be properly added to the current block
        ///  - no shadowed part, no prefix
        ///  - offsets to be applied properly
        ///
        /// Delta chain:
        ///     base    .....
        ///              1 3
        ///     delta-0 .  ..
        ///             0
        ///     delta-1    ..
        fn test_edit_tree_insert_on_leaf_right_touch_delete() {
            let chain = TestChain::new(
                5,
                &[
                    // delta-0
                    &[(1, 2, 0)],
                    // delta-1
                    &[(0, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert an Edit that gets removed by the higher edit
        ///
        /// They both fully overlap: one deletion after one insertion of same
        /// size
        /// We expect:
        ///   - the shadowed part to be dropped (no prefix, no suffix)
        ///   - this should produce a delta with no effect
        ///   - there's currently no guarantee on what's the shape of the tree
        ///     in that case
        ///
        /// Delta chain:
        ///     base    .
        ///             0
        ///     delta-0 +.
        ///             0
        ///     delta-1 .
        fn test_edit_tree_insert_then_delete() {
            let chain = TestChain::new(
                1,
                &[
                    // delta-0
                    &[(0, 0, 1)],
                    // delta-1
                    &[(0, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert a lower edit between two higher one without touching them
        /// directly.
        ///
        /// - the high edits on the right of the insert should have its offset
        ///   adjusted.
        ///
        /// I   |________|--|_________________|
        ///              |  |
        ///              |  |
        /// d0  |--|_____|##|__|--|___________|
        ///     |  |           |  |
        ///     |  |           |  |
        /// d1  |##|___________|##|___________|
        fn test_edit_tree_simple_central_insert() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(3, 1, 1)],
                    // delta-1
                    &[(0, 1, 1), (5, 1, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Tests a configuration in which, atop a single higher Edit
        ///   - a left outer insertion is performed
        ///   - then an insert between the previous edit and the left insertion
        ///   - and finally an update-insert to the right of the others
        ///
        /// We expect:
        ///   - four different blocks, all disjoint
        ///   - offsets to be applied properly
        ///
        /// I   |--|__|_____|--|
        ///     |  |  |\     \   \
        ///     |  |  | \     \    \
        /// d0  |##|__|++|__|__|#####|
        ///                 |\
        ///                 | \
        /// d1  |___________|++|________|
        fn test_edit_tree_central_insert_with_insertions() {
            let chain = TestChain::new(
                5,
                &[
                    // delta-0
                    &[(0, 1, 1), (2, 0, 1), (4, 1, 2)],
                    // delta-1
                    &[(4, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert a deletion edit between two deletions, and an insertion
        /// touching the right deletion.
        ///
        /// We expect:
        ///   - three different blocks, all disjoint
        ///   - offsets to be applied properly
        ///
        /// I   |________|--|______________|
        ///              | /              /|
        ///              |/              / |
        /// d0  |-----|__|___________|--|++|
        ///     |    /               / /
        ///     |  /            /=====/
        ///     |/             //
        /// d1  |______________|__|
        fn test_edit_tree_central_insert_with_deletions() {
            let chain = TestChain::new(
                9,
                &[
                    // delta-0
                    &[(3, 1, 0), (9, 0, 1)],
                    //delta-1
                    &[(0, 2, 0), (7, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert a lower edit that only two the right side of a pair
        ///
        /// I   |___________|--------|________|
        ///                 |        |
        ///                 |        |
        /// d0  |--|________|##|--|##|________|
        ///     |  |           |  |
        ///     |  |           |  |
        /// d1  |##|___________|##|___________|
        fn test_edit_tree_simple_right_child_descent() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(4, 3, 3)],
                    // delta-1
                    &[(0, 1, 1), (5, 1, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert several edits to the right, including one overlapping the
        /// higher Edit
        ///
        /// We expect:
        ///   - three different blocks, with proper offsetting applied
        ///   - the central block to have no effect (insertion then deletion)
        ///
        /// I   |__|__|--|
        ///     |\  \\  \ \
        ///     | \  \ \  \\
        /// d0  |++|__|--|__|
        ///           | /
        ///           |/
        /// d1  |_____|__|
        fn test_edit_tree_multiple_right_child_descent() {
            let chain = TestChain::new(
                3,
                &[
                    // delta-0
                    &[(0, 0, 1), (1, 0, 1), (2, 1, 0)],
                    // delta-1
                    &[(2, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Inserting Edits on both sides of the tree, with overlap and offsets
        ///
        /// We expect:
        ///  - three blocks, with proper offsets applied
        ///
        /// I   |-----|_______________________|
        ///     |     |
        ///     |     |
        /// d0  |--|##|________|--|___________|
        ///     |  |           |  |
        ///     |  |           |  |
        /// d1  |##|___________|##|___________|
        fn test_edit_tree_simple_left_child_descent() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(0, 2, 2)],
                    // delta-1
                    &[(0, 1, 1), (5, 1, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Complex scenario testing for multiple to-left touching insertions,
        /// using three deltas
        ///
        /// We expect:
        ///   - offsets to be applied properly
        ///   - two edit blocks as a result
        ///
        /// I   |__|-----|_____|
        ///        |   /
        ///        | /
        /// d0  |__|_____|
        ///        |\     \=====\
        ///        | \     \     \
        /// d1  |__|++|--|__|++|++|
        ///           |  |     |\
        ///           |  |     | \
        /// d2  |_____|##|_____|++|__|
        fn test_edit_tree_multiple_left_child_descent() {
            let chain = TestChain::new(
                5,
                &[
                    // delta-0
                    &[(1, 2, 0)],
                    // delta-1
                    &[(1, 0, 1), (3, 0, 2)],
                    // delta-2
                    &[(2, 1, 1), (5, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Insert a lower edit that only two the lift side of the pair
        ///
        /// - the inserted low edit do offset the higher range.
        ///
        /// XXX should we test both direction?
        ///
        /// I   |________|--|_________________|
        ///              |  |
        ///              |  |
        /// d0  |-----|__|##|__|--------|_____|
        ///     |    /        /       /
        ///     |   /        /      /
        /// d1  |--|________|##|--|_____|
        ///     |  |           |  |
        ///     |  |           |  |
        /// d2  |##|___________|##|_____|
        fn test_edit_tree_single_touches_and_offsets() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(3, 1, 1)],
                    // delta-1
                    &[(0, 2, 1), (5, 3, 2)],
                    // delta-2
                    &[(0, 1, 1), (5, 1, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Tests that regrouping of offsetted Edits give the proper results
        ///
        /// I   |--|_____|--|
        ///     | /     / /
        ///     |/     //
        /// d0  |--|__|
        ///     | /  /|
        ///     |/  / |
        /// d1  |__|++|
        fn test_edit_tree_offsets_groups() {
            let chain = TestChain::new(
                4,
                &[
                    // delta-0
                    &[(0, 1, 0), (3, 1, 0)],
                    // delta-1
                    &[(0, 1, 0), (2, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Inserts an Edit exactly filling the gap between both higher Edits
        ///
        /// We expect a single block, with proper offsets
        ///
        /// Delta chain:
        ///     base      .
        ///               0
        ///     delta-0  +.
        ///              01
        ///     delta-1 +.
        fn test_edit_tree_simple_perfect_gap_fill() {
            let chain = TestChain::new(
                1,
                &[
                    // delta-0
                    &[(0, 0, 1)],
                    // delta-1
                    &[(0, 0, 1), (1, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Tests a configuration inserting a gap-filling Edit, that fully
        /// overlaps the higher Edits, but also grows in size (positive offset)
        ///
        /// We expect a single block, with proper offsets
        ///
        /// I   |-----|
        ///     |       \
        ///     |         \
        /// d0  |-----|##|--|
        ///     |    /  / /
        ///     |   /  //
        /// d1  |##|__|
        fn test_edit_tree_growing_overlap_gap_fill() {
            let chain = TestChain::new(
                2,
                &[
                    // delta-0
                    &[(0, 2, 4)],
                    // delta-1
                    &[(0, 2, 1), (3, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// insert an edit that overlap with two higher edits
        ///
        /// So it get 5 part:
        ///  - a prefix (inserted)
        ///  - a left shadowed part (dropped)
        ///  - a middle part (inserted)
        ///  - a right shadowed part (dropped)
        ///  - a suffix (inserted)
        ///
        /// I   |-----|___________|
        ///     |      \==============\
        ///     |                      \
        /// d0  |##|-----|#####|-----|##|___________|
        ///        |     |     |     |
        ///        |     |     |     |
        /// d1  |__|#####|_____|#####|______________|
        fn test_edit_tree_touch_both_children() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(0, 2, 8)],
                    // delta-1
                    &[(1, 2, 2), (5, 2, 2)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// insert an edit that perfectly fit between two higher edits
        ///
        /// So it get 3 part:
        ///  - a left shadowed part (dropped)
        ///  - a middle part (inserted)
        ///  - a right shadowed part (dropped)
        ///
        /// high: .##..##.
        /// low:  ...##...
        fn test_edit_tree_touch_both_children_no_overlap() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(3, 2, 2)],
                    // delta-1
                    &[(1, 2, 2), (5, 2, 2)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Test insertion of an Edit filling a gap while not fully overlapping
        /// one of its higher edits. There's also an extra separate edit, to
        /// complexify the structure of the tree.
        ///
        /// We expect two blocks, with proper offsets
        ///
        /// I   |__|__|
        ///        |\=====\
        ///        |       \
        /// d0  |--|--|++|--|__|
        ///     |    /   / / //
        ///     |   /   // / /
        /// d1  |##|___|__|++|
        fn test_edit_tree_gap_fill_semi_overlap() {
            let chain = TestChain::new(
                2,
                &[
                    // delta-0
                    &[(1, 0, 3)],
                    // delta-1
                    &[(0, 2, 1), (3, 1, 0), (5, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// insert an edit that overlap with multiple higher edit
        ///
        /// This test involves
        ///
        /// - filing 3 gaps, resulting in 4 highers edit getting merged together
        /// - a surviving prefix, but not surviving suffix
        /// - one of the merged higher edit is a pure deletion of content
        ///   inserted by the lower one. So the resulting list of edit data
        ///   involve two consecutives pieces of the lower edit.
        ///
        /// I   |-----|_______________________|
        ///     |      \=================\
        ///     |                         \
        /// d0  |##|--|##|--|##|--|##|-----|--|____________________|
        ///        |  |  |   \  \ |  |      /
        ///        |  |  |    \  \|  |    /
        /// d1  |__|##|__|#####|__|__|##|____________________|
        fn test_edit_tree_multi_gap_fill_1() {
            let chain = TestChain::new(
                10,
                &[
                    // delta-0
                    &[(0, 2, 9)],
                    // delta-1
                    &[(1, 1, 1), (3, 1, 2), (5, 1, 0), (7, 3, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Tests insertion of an Edit covering (and gap-filling) three higher
        /// edits. Two of them are pure insertions. There's also an edit away
        /// from the rest to complexify the tree.
        ///
        /// We expect two blocks, with proper offsets. The main block should
        /// have six pieces, three from the higher edits, two "gap-fills", and
        /// the trailing part of the lower edit.
        ///
        /// I   |--------|______________|
        ///     |          \
        ///     |            \
        /// d0  |--|##|##|#####|_____|--------|
        ///     |  |  |\  \\           \     /
        ///     |  |  | \  \ \           \  /
        /// d1  |##|__|++|__|++|___________|
        fn test_edit_tree_multi_gap_fill_2() {
            let chain = TestChain::new(
                8,
                &[
                    // delta-0
                    &[(0, 3, 5)],
                    // delta-1
                    &[(0, 1, 1), (2, 0, 1), (3, 0, 1), (7, 3, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Tests a simple gap-fill scenario, with offsetting edits, after which
        /// an insertion is performed to the right. Offsets should have been
        /// applied properly for this to work.
        ///
        /// I   |--------|__|
        ///     |      /  //
        ///     |    /  / /
        /// d0  |##|__|++|
        ///     |\  \\ \=====\
        ///     | \   \\   \  \
        /// d1  |++|__|++|__|++|__|
        fn test_edit_tree_gap_fill_then_insertion() {
            let chain = TestChain::new(
                4,
                &[
                    // delta-0
                    &[(0, 3, 1), (4, 0, 1)],
                    // delta-1
                    &[(0, 0, 1), (1, 0, 1), (2, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Mostly the same as [`test_edit_tree_gap_fill_then_insertion`],
        /// except the final insertion is done on the "gap-filled" block, and
        /// there's a separate deletion occurring before the gap-fill.
        ///
        /// I   |-----|__|__|
        ///     |   /  //  /|
        ///     | /  / /  / |
        /// d0  |__|++|--|++|
        ///        |\  \ |
        ///        | \  \|
        /// d1  |__|++|__|__|
        fn test_edit_tree_gap_fill_then_touching_insertion() {
            let chain = TestChain::new(
                4,
                &[
                    // delta-0
                    &[(0, 2, 0), (3, 0, 1), (4, 0, 1)],
                    // delta-1
                    &[(1, 0, 1), (2, 1, 0)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// Two gap-fills in a row, on the same block, with shadowed edits,
        /// and a separate sequence of edits that should account for the offsets
        /// of the gap-fills to its left.
        ///
        /// I   |___________|
        ///     | \
        ///     |   \
        /// d0  |--|++|__|________|
        ///     | /  /|  |\        \\
        ///     |/  / |  | \        \ \
        /// d1  |__|++|--|--|_____|__|++|
        ///        |\  \   /     /|  |\
        ///        | \  \ /     / |  | \
        /// d2  |__|++|__|_____|++|__|++|__|
        fn test_edit_tree_complex_gap_fill() {
            let chain = TestChain::new(
                4,
                &[
                    // delta-0
                    &[(0, 0, 2)],
                    // delta-1
                    &[(0, 1, 0), (2, 0, 1), (3, 0, 1), (6, 0, 1)],
                    // delta-2
                    &[(1, 0, 1), (2, 2, 0), (6, 0, 1), (7, 0, 1)],
                ],
            );

            check_chain(chain);
        }

        #[test]
        /// A gap fill occurring on the first delta of three (lowest), normally
        /// covering several nodes of the tree.
        ///
        /// I   |-----|_____|--|
        ///     |     |     |    \
        ///     |     |     |      \
        /// d0  |#####|_____|##|##|##|
        ///                    |\  \\
        ///                    | \  \ \
        /// d1  |--|_____|--|__|++|__|++|__|
        ///     |  |     | /  /|           |\
        ///     |  |     |/  / |           | \
        /// d2  |##|_____|__|++|___________|++|
        fn test_edit_tree_complex_gap_fill_multiple_levels() {
            let chain = TestChain::new(
                5,
                &[
                    // delta-0
                    &[(0, 2, 2), (4, 1, 3)],
                    // delta-1
                    &[(5, 0, 1), (6, 0, 1)],
                    // delta-2
                    &[(0, 1, 1), (3, 1, 0), (5, 0, 1), (9, 0, 1)],
                ],
            );

            check_chain(chain);
        }
    }
}
