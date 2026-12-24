//! Comparing two manifests, however their entries are stored.

use std::cmp::Ordering;
use std::marker::PhantomData;

use crate::revlog::RevlogError;
use crate::revlog::manifest::DecodedManifestEntry;
use crate::utils::hg_path::HgPath;

/// An iterator over the entries of a manifest, sorted by path.
///
/// The methods are on the iterator so that the entries can be small references
/// into data that only the iterator knows.
pub(super) trait SortedEntries<'a>: Iterator<Item: Copy> {
    /// Returns the path of `entry`, which comes from this iterator. The path is
    /// also empty if the entry is malformed, in which case decoding it fails.
    fn path(&self, entry: Self::Item) -> &'a HgPath;

    /// Decodes `entry`, which comes from this iterator.
    fn decode(
        &self,
        entry: Self::Item,
    ) -> Result<DecodedManifestEntry<'a>, RevlogError>;

    /// Returns true if `entry`, from this iterator, and `other_entry`, from
    /// `other`, are stored as the same line. This has to be fast, as we first
    /// call it on most pairs of entries. If it returns false, the entries can
    /// still be equal once decoded.
    fn is_same_line(
        &self,
        entry: Self::Item,
        other: &Self,
        other_entry: Self::Item,
    ) -> bool;
}

/// What two manifests have for a path.
pub(super) enum ManifestPair<T> {
    /// The path is only in the left manifest.
    Left(T),
    /// The path is only in the right manifest.
    Right(T),
    /// The line is the same in both manifests. This is the left entry.
    Same(T),
    /// The path is in both manifests, but the lines are not the same.
    Both(T, T),
}

/// An iterator over the paths of two manifests, in order.
pub(super) struct ManifestPairs<'a, I: SortedEntries<'a>> {
    /// The left manifest.
    left: PeekedEntries<'a, I>,
    /// The right manifest.
    right: PeekedEntries<'a, I>,
}

/// One side of [`ManifestPairs`].
///
/// This is a [`std::iter::Peekable`] that gives access to the iterator, and
/// that only moves forward when we need the next entry. Moving as soon as we
/// take an entry makes a diff take twice as long.
struct PeekedEntries<'a, I: SortedEntries<'a>> {
    /// The entries after [`Self::current`].
    entries: I,
    /// The entry that we read last.
    current: Option<I::Item>,
    /// True if we have to read an entry before using [`Self::current`].
    advance: bool,
    /// The manifest that the entries borrow from.
    manifest: PhantomData<&'a ()>,
}

impl<'a, I: SortedEntries<'a>> PeekedEntries<'a, I> {
    /// Starts at the first of `entries`.
    fn new(entries: I) -> Self {
        Self { entries, current: None, advance: true, manifest: PhantomData }
    }

    /// Returns the next entry without taking it.
    fn peek(&mut self) -> Option<I::Item> {
        if self.advance {
            self.current = self.entries.next();
            self.advance = false;
        }
        self.current
    }

    /// Takes the entry that [`Self::peek`] returned.
    fn take(&mut self) {
        self.advance = true;
    }
}

impl<'a, I: SortedEntries<'a>> ManifestPairs<'a, I> {
    /// Walks `left` and `right` together.
    pub(super) fn new(left: I, right: I) -> Self {
        Self {
            left: PeekedEntries::new(left),
            right: PeekedEntries::new(right),
        }
    }
}

impl<'a, I: SortedEntries<'a>> Iterator for ManifestPairs<'a, I> {
    type Item = ManifestPair<I::Item>;

    // This is in the loop over all the entries: a diff takes more than twice
    // as long without inlining.
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (left, right) = match (self.left.peek(), self.right.peek()) {
            (None, None) => return None,
            (Some(left), None) => {
                self.left.take();
                return Some(ManifestPair::Left(left));
            }
            (None, Some(right)) => {
                self.right.take();
                return Some(ManifestPair::Right(right));
            }
            (Some(left), Some(right)) => (left, right),
        };
        let (entries, others) = (&self.left.entries, &self.right.entries);
        // Most entries are the same in both manifests, so look for that first,
        // with a single comparison.
        if entries.is_same_line(left, others, right) {
            self.left.take();
            self.right.take();
            return Some(ManifestPair::Same(left));
        }
        Some(match entries.path(left).cmp(others.path(right)) {
            Ordering::Less => {
                self.left.take();
                ManifestPair::Left(left)
            }
            Ordering::Equal => {
                self.left.take();
                self.right.take();
                ManifestPair::Both(left, right)
            }
            Ordering::Greater => {
                self.right.take();
                ManifestPair::Right(right)
            }
        })
    }
}

/// A difference between two manifests at one path.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum ManifestDiffItem<'a> {
    /// The path is only in the left manifest.
    Removed(DecodedManifestEntry<'a>),
    /// The path is only in the right manifest.
    Added(DecodedManifestEntry<'a>),
    /// The path is in both manifests, with a different node or flags.
    Changed(DecodedManifestEntry<'a>, DecodedManifestEntry<'a>),
    /// The path is the same in both manifests. Only yielded on request.
    Clean(&'a HgPath),
}

/// Returns an iterator over the differences from `left` to `right`. If `clean`
/// is true, includes the paths that are the same in both.
///
/// It compares the entries without decoding them, so that it only decodes
/// the ones that differ. It ignores a malformed entry that is the same in both
/// if `clean` is false.
///
/// The iterator is boxed so that its code is compiled in this crate, where it
/// can inline the methods of `I`. With `impl Iterator`, comparing two manifests
/// from another crate takes twice as long.
// TODO: This is at least the fourth implementation of manifest diffing we have.
// At some point we should unify it with the diffing done for hg update, and
// the diffing done for computing deltas.
pub(super) fn diff_entries<'a, I: SortedEntries<'a> + 'a>(
    left: I,
    right: I,
    clean: bool,
) -> Box<dyn Iterator<Item = Result<ManifestDiffItem<'a>, RevlogError>> + 'a> {
    let mut pairs = ManifestPairs::new(left, right);
    Box::new(std::iter::from_fn(move || {
        loop {
            let item = match pairs.next()? {
                ManifestPair::Left(entry) => pairs
                    .left
                    .entries
                    .decode(entry)
                    .map(ManifestDiffItem::Removed),
                ManifestPair::Right(entry) => pairs
                    .right
                    .entries
                    .decode(entry)
                    .map(ManifestDiffItem::Added),
                ManifestPair::Same(_) if !clean => continue,
                ManifestPair::Same(entry) => {
                    let path = pairs.left.entries.path(entry);
                    if path.is_empty() {
                        let entry = pairs.left.entries.decode(entry);
                        entry.map(|entry| ManifestDiffItem::Clean(entry.path))
                    } else {
                        Ok(ManifestDiffItem::Clean(path))
                    }
                }
                ManifestPair::Both(left, right) => {
                    match (
                        pairs.left.entries.decode(left),
                        pairs.right.entries.decode(right),
                    ) {
                        (Err(e), _) | (_, Err(e)) => Err(e),
                        (Ok(left), Ok(right)) if left != right => {
                            Ok(ManifestDiffItem::Changed(left, right))
                        }
                        (Ok(_), Ok(_)) if !clean => continue,
                        (Ok(left), Ok(_)) => {
                            Ok(ManifestDiffItem::Clean(left.path))
                        }
                    }
                }
            };
            return Some(item);
        }
    }))
}
