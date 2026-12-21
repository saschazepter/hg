// dirstate_map.rs
//
// Copyright 2019 Raphaël Gomès <rgomes@octobus.net>
//           2025 Georges Racinet <georges.racinet@cloudcrane.io>
//
// This software may be used and distributed according to the terms of the
// GNU General Public License version 2 or any later version.
//! Bindings for the `hg::dirstate::dirstate_map` file provided by the
//! `hg-core` package.

use std::sync::RwLockReadGuard;
use std::sync::RwLockWriteGuard;

use hg::DirstateParents;
use hg::dirstate::StateMapIter;
use hg::dirstate::dirstate_map::DirstateEntryReset;
use hg::dirstate::dirstate_map::DirstateIdentity as CoreDirstateIdentity;
use hg::dirstate::dirstate_map::DirstateMapWriteMode;
use hg::dirstate::dirstate_map::PathData;
use hg::dirstate::entry::DirstateEntry;
use hg::dirstate::entry::HgFsState;
use hg::dirstate::entry::TruncatedTimestamp;
use hg::dirstate::on_disk::DirstateV2ParseError;
use hg::dirstate::on_disk::V2SerializationInfo;
use hg::dirstate::on_disk::WriteNodeVisit;
use hg::dirstate::owning::OwningDirstateMap;
use hg::utils::files::normalize_case;
use hg::utils::hg_path::HgPath;
use pyo3::exceptions::PyKeyError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use pyo3::types::PyBytesMethods;
use pyo3::types::PyDict;
use pyo3::types::PyDictMethods;
use pyo3::types::PyList;
use pyo3::types::PyTuple;
use pyo3_sharedref::PyShareable;
use pyo3_sharedref::py_shared_iterator;

use super::copy_map::CopyMap;
use super::item::DirstateItem;
use crate::exceptions::dirstate_error;
use crate::exceptions::map_try_lock_error;
use crate::node::PyNode;
use crate::node::node_from_py_bytes;
use crate::path::PyHgPathBuf;
use crate::path::PyHgPathDirstateV2Result;
use crate::path::PyHgPathRef;
use crate::utils::HgPyErrExt;
use crate::utils::PyBytesDeref;

/// Type alias to satisfy Clippy in `DirstateMap::reset_state)`
///
/// It is *not* the same as [`super::item::UncheckedTruncatedTimeStamp`] and
/// this is worth reviewing.
type UncheckedTruncatedTimeStamp = Option<(i64, u32, bool)>;

#[pyclass(mapping)]
pub struct DirstateMap {
    pub(super) inner: PyShareable<OwningDirstateMap>,
}

#[pymethods]
impl DirstateMap {
    #[staticmethod]
    #[pyo3(signature = (on_disk, identity))]
    /// Returns a `(dirstate_map, parents)` tuple
    ///
    /// The Python call site is using the positional argument style, hence
    /// despite the fact that `identity` can be `None`, we specify the
    /// matching signature.
    fn new_v1(
        py: Python,
        on_disk: Py<PyBytes>,
        identity: Option<&Bound<'_, DirstateIdentity>>,
    ) -> PyResult<Py<PyTuple>> {
        let on_disk = PyBytesDeref::new(py, on_disk);
        let (map, parents) = OwningDirstateMap::new_v1(
            on_disk,
            identity.map(|i| i.borrow().inner),
        )
        .map_err(|e| dirstate_error(py, e))?;
        let map = Self { inner: map.into() };
        let parents = (PyNode(parents.p1), PyNode(parents.p2));
        Ok((map, parents).into_pyobject(py)?.into())
    }

    #[staticmethod]
    #[pyo3(signature = (on_disk, data_size, tree_metadata, uuid, identity))]
    fn new_v2(
        py: Python,
        on_disk: Py<PyBytes>,
        data_size: usize,
        tree_metadata: &Bound<'_, PyBytes>,
        uuid: &Bound<'_, PyBytes>,
        identity: Option<&Bound<'_, DirstateIdentity>>,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: OwningDirstateMap::new_v2(
                PyBytesDeref::new(py, on_disk),
                data_size,
                tree_metadata.as_bytes(),
                uuid.as_bytes().to_owned(),
                identity.map(|i| i.borrow().inner),
            )
            .map_err(|e| dirstate_error(py, e))?
            .into(),
        })
    }

    #[staticmethod]
    fn new_empty() -> PyResult<Self> {
        Ok(Self { inner: OwningDirstateMap::new_empty(None).into() })
    }

    fn clear(slf: &Bound<'_, Self>) -> PyResult<()> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner.clear();
            Ok(())
        })
    }

    #[pyo3(signature = (key, default=None))]
    fn get(
        slf: &Bound<'_, Self>,
        key: &Bound<'_, PyBytes>,
        default: Option<Py<PyAny>>,
    ) -> PyResult<Option<Py<PyAny>>> {
        let path = HgPath::new(key.as_bytes());

        Self::with_inner_read(slf, |_self_ref, inner| {
            match inner.get(path).map_err(|e| dirstate_error(slf.py(), e))? {
                Some(entry) => Ok(Some(
                    DirstateItem::new_as_py(slf.py(), entry)?.into_any(),
                )),
                None => Ok(default),
            }
        })
    }

    fn set_tracked(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
    ) -> PyResult<bool> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .set_tracked(HgPath::new(f.as_bytes()))
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn set_untracked(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
    ) -> PyResult<bool> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .set_untracked(HgPath::new(f.as_bytes()))
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn set_clean(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
        mode: u32,
        size: u32,
        mtime: (i64, u32, bool),
    ) -> PyResult<()> {
        let (mtime_s, mtime_ns, second_ambiguous) = mtime;
        let timestamp = TruncatedTimestamp::new_truncate(
            mtime_s,
            mtime_ns,
            second_ambiguous,
        );

        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .set_clean(HgPath::new(f.as_bytes()), mode, size, timestamp)
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn set_state(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
        mode: u32,
        size: u32,
        mtime: Option<(i64, u32, bool)>,
        modified: bool,
    ) -> PyResult<()> {
        let mtime = mtime.map(|(mtime_s, mtime_ns, second_ambiguous)| {
            TruncatedTimestamp::new_truncate(
                mtime_s,
                mtime_ns,
                second_ambiguous,
            )
        });

        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .set_state(
                    HgPath::new(f.as_bytes()),
                    mode,
                    size,
                    mtime,
                    modified,
                )
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn set_possibly_dirty(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
    ) -> PyResult<()> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .set_possibly_dirty(HgPath::new(f.as_bytes()))
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn drop_cache_info(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
    ) -> PyResult<()> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .drop_cache_info(HgPath::new(f.as_bytes()))
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    #[pyo3(signature = (f,
                        wc_tracked=false,
                        p1_tracked=false,
                        p2_info=false,
                        has_meaningful_mtime=true,
                        parentfiledata=None))]
    fn reset_state(
        slf: &Bound<'_, Self>,
        f: &Bound<'_, PyBytes>,
        wc_tracked: bool,
        p1_tracked: bool,
        p2_info: bool,
        has_meaningful_mtime: bool,
        parentfiledata: Option<(u32, u32, UncheckedTruncatedTimeStamp)>,
    ) -> PyResult<()> {
        let mut has_meaningful_mtime = has_meaningful_mtime;
        let parent_file_data = match parentfiledata {
            None => {
                has_meaningful_mtime = false;
                None
            }
            Some(data) => {
                let (mode, size, mtime_info) = data;
                let mtime = if let Some(mtime_info) = mtime_info {
                    let (mtime_s, mtime_ns, second_ambiguous) = mtime_info;
                    let timestamp = TruncatedTimestamp::new_truncate(
                        mtime_s,
                        mtime_ns,
                        second_ambiguous,
                    );
                    Some(timestamp)
                } else {
                    has_meaningful_mtime = false;
                    None
                };
                Some(HgFsState { mode_size: Some((mode, size)), mtime })
            }
        };

        let reset = DirstateEntryReset {
            filename: HgPath::new(f.as_bytes()),
            wc_tracked,
            p1_tracked,
            p2_info,
            has_meaningful_mtime,
            parent_file_data_opt: parent_file_data,
            from_empty: false,
            set_parents_mtime: false,
        };

        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .reset_state(reset)
                .map_err(|e| dirstate_error(slf.py(), e))?;
            Ok(())
        })
    }

    fn hastrackeddir(
        slf: &Bound<'_, Self>,
        d: &Bound<'_, PyBytes>,
    ) -> PyResult<bool> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner
                .has_tracked_dir(HgPath::new(d.as_bytes()))
                .into_pyerr(slf.py())
        })
    }

    fn hasdir(slf: &Bound<'_, Self>, d: &Bound<'_, PyBytes>) -> PyResult<bool> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner.has_dir(HgPath::new(d.as_bytes())).into_pyerr(slf.py())
        })
    }

    /// Returns suitable data for writing on disk in v1 format
    ///
    /// Despite the name, this is not a mutation of the object.
    fn write_v1(
        slf: &Bound<'_, Self>,
        py: Python,
        p1: &Bound<'_, PyBytes>,
        p2: &Bound<'_, PyBytes>,
    ) -> PyResult<Py<PyBytes>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let parents = DirstateParents {
                p1: node_from_py_bytes(p1)?,
                p2: node_from_py_bytes(p2)?,
            };
            let packed =
                inner.pack_v1(parents).map_err(|e| dirstate_error(py, e))?;
            // TODO optim, see `write_v2()`
            Ok(PyBytes::new(py, &packed).unbind())
        })
    }

    /// Returns suitable new data for writing on disk in v2 format
    ///
    /// Despite the name, this is not a mutation of the object.
    ///
    /// The new data together with whether that data should be appended to
    /// the existing data file whose content is at `self.on_disk` (True),
    /// instead of written to a new data file (False).
    fn write_v2(
        slf: &Bound<'_, Self>,
        py: Python,
        write_mode: usize,
    ) -> PyResult<Py<PyTuple>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let rust_write_mode = match write_mode {
                0 => DirstateMapWriteMode::Auto,
                1 => DirstateMapWriteMode::ForceNewDataFile,
                2 => DirstateMapWriteMode::ForceAppend,
                _ => DirstateMapWriteMode::Auto, // XXX should we error out?
            };
            let V2SerializationInfo { data, metadata, appended } = inner
                .pack_v2(rust_write_mode, None::<WriteNodeVisit>)
                .map_err(|e| dirstate_error(py, e))?;
            // TODO optim. In theory we should be able to avoid these copies,
            // since we have full ownership of `data` and `metadata`.
            // But the copy is done by CPython itself, in
            // `PyBytes_FromStringAndSize()`. Perhaps something better can
            // be done with `PyBytes_FromObject` (buffer protocol).
            let packed = PyBytes::new(py, &data).unbind();
            let tree_metadata = PyBytes::new(py, metadata.as_bytes()).unbind();
            Ok((packed, tree_metadata, appended).into_pyobject(py)?.into())
        })
    }

    fn filefoldmapasdict(
        slf: &Bound<'_, Self>,
        py: Python,
    ) -> PyResult<Py<PyDict>> {
        let dict = PyDict::new(py);
        Self::with_inner_read(slf, |_self_ref, inner| {
            for item in inner.iter() {
                let (path, entry) =
                    item.map_err(|e| dirstate_error(slf.py(), e))?;
                if !entry.removed() {
                    let key = normalize_case(path);
                    dict.set_item(PyHgPathBuf(key), PyHgPathRef(path))?;
                }
            }
            Ok(())
        })?;
        Ok(dict.unbind())
    }

    fn __len__(slf: &Bound<'_, Self>) -> PyResult<usize> {
        Self::with_inner_read(slf, |_self_ref, inner| Ok(inner.len()))
    }

    fn __contains__(
        slf: &Bound<'_, Self>,
        // TODO we should accept PyAny and return false if wrong type
        // review similar "protocol" methods (see example in dirs_multiset)
        key: &Bound<'_, PyBytes>,
    ) -> PyResult<bool> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            inner
                .contains_key(HgPath::new(key.as_bytes()))
                .map_err(|e| dirstate_error(slf.py(), e))
        })
    }

    fn __getitem__(
        slf: &Bound<'_, Self>,
        key: &Bound<'_, PyBytes>,
    ) -> PyResult<Py<DirstateItem>> {
        let key_bytes = key.as_bytes();
        let path = HgPath::new(key_bytes);
        Self::with_inner_read(slf, |_self_ref, inner| {
            match inner.get(path).map_err(|e| dirstate_error(slf.py(), e))? {
                Some(entry) => DirstateItem::new_as_py(slf.py(), entry),
                None => Err(PyKeyError::new_err(
                    String::from_utf8_lossy(key_bytes).to_string(),
                )),
            }
        })
    }

    fn keys(slf: &Bound<'_, Self>) -> PyResult<DirstateMapKeysIterator> {
        DirstateMapKeysIterator::new(slf)
    }

    fn items(slf: &Bound<'_, Self>) -> PyResult<DirstateMapItemsIterator> {
        DirstateMapItemsIterator::new(slf)
    }

    fn __iter__(slf: &Bound<'_, Self>) -> PyResult<DirstateMapKeysIterator> {
        Self::keys(slf)
    }

    fn copymap(slf: &Bound<'_, Self>) -> PyResult<Py<CopyMap>> {
        CopyMap::new(slf).and_then(|cm| Py::new(slf.py(), cm))
    }

    fn tracked_dirs(slf: &Bound<'_, Self>, py: Python) -> PyResult<Py<PyList>> {
        // core iterator is not exact sized, we cannot use `PyList::new`
        let dirs = PyList::empty(py);
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            for path in
                inner.iter_tracked_dirs().map_err(|e| dirstate_error(py, e))?
            {
                dirs.append(PyHgPathDirstateV2Result(path))?;
            }
            Ok(())
        })?;
        Ok(dirs.unbind())
    }

    fn setparents_fixup(
        slf: &Bound<'_, Self>,
        py: Python,
    ) -> PyResult<Py<PyDict>> {
        let dict = PyDict::new(py);
        let copies = Self::with_inner_write(slf, |_self_ref, mut inner| {
            inner.setparents_fixup().map_err(|e| dirstate_error(slf.py(), e))
        })?;

        // it might be interesting to try and use the `IntoPyDict` trait,
        // but it does about the same thing
        // but that would require performing the inner `as_bytes()` as well
        for (key, value) in copies {
            dict.set_item(PyHgPathBuf(key), PyHgPathBuf(value))?;
        }
        Ok(dict.unbind())
    }

    /// Every path of the map as `(path, file_item?, directory_mtime?)`,
    ///
    /// files will alway have a file_item entry. directory have it set to None,
    /// and may have a `directory_mtime` entry if any mtime is cached.
    ///
    /// The directory mtime is expressed as `(seconds, nanoseconds,
    /// second_ambiguous)`
    fn debug_iter(
        slf: &Bound<'_, Self>,
        py: Python,
        all: bool,
    ) -> PyResult<Py<PyAny>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            // the iterator returned by `debug_iter()` does not
            // implement ExactSizeIterator, which is needed by
            // `PyList::new()`, so we need to collect. Probably not a
            // performance issue, as this is a debug method.
            let as_vec: PyResult<Vec<_>> = inner
                .debug_iter(all)
                .map(|path_data| {
                    let (path, data) =
                        path_data.map_err(|e| dirstate_error(slf.py(), e))?;
                    let (item, mtime) = match data {
                        PathData::Entry(entry) => {
                            (Some(DirstateItem::new_as_py(py, entry)?), None)
                        }
                        PathData::CachedDirectory { mtime } => (
                            None,
                            Some((
                                mtime.truncated_seconds(),
                                mtime.nanoseconds(),
                                mtime.second_ambiguous,
                            )),
                        ),
                        PathData::None => (None, None),
                    };
                    Ok((PyHgPathRef(path), item, mtime))
                })
                .collect();
            // `IntoPyObject` on `Vec` and `&[T]` gives  `PyList` or `PyBytes`
            Ok(as_vec?.into_pyobject(py)?.unbind())
        })
    }
}

py_shared_iterator!(
    // Safety: the functions convert the items to new Python objects
    unsafe DirstateMapKeysIterator,
    PyBytes,
    DirstateMap,
    inner,
    StateMapIter<'static>,
    |dsm| dsm.iter(),
    DirstateMap::keys_next_result
);

py_shared_iterator!(
    // Safety: the functions convert the items to new Python objects
    unsafe DirstateMapItemsIterator,
    PyTuple,
    DirstateMap,
    inner,
    StateMapIter<'static>,
    |dsm| dsm.iter(),
    DirstateMap::items_next_result
);

impl DirstateMap {
    fn keys_next_result(
        py: Python,
        res: Result<(&HgPath, DirstateEntry), DirstateV2ParseError>,
    ) -> PyResult<Option<Py<PyBytes>>> {
        let key = res.map_err(|e| dirstate_error(py, e))?.0;
        Ok(Some(PyHgPathRef(key).into_pyobject(py)?.unbind()))
    }

    fn items_next_result(
        py: Python,
        res: Result<(&HgPath, DirstateEntry), DirstateV2ParseError>,
    ) -> PyResult<Option<Py<PyTuple>>> {
        let (key, entry) = res.map_err(|e| dirstate_error(py, e))?;
        let py_entry = DirstateItem::new_as_py(py, entry)?;
        Ok(Some((PyHgPathRef(key), py_entry).into_pyobject(py)?.into()))
    }

    pub(super) fn with_inner_read<'py, T>(
        slf: &Bound<'py, Self>,
        f: impl FnOnce(
            &PyRef<'py, Self>,
            RwLockReadGuard<OwningDirstateMap>,
        ) -> PyResult<T>,
    ) -> PyResult<T> {
        let self_ref = slf.borrow();
        // Safety: the owner is the right one. We will anyway
        // not actually `share` it.
        let shareable_ref = unsafe { self_ref.inner.borrow_with_owner(slf) };
        let guard = shareable_ref.try_read().map_err(map_try_lock_error)?;
        f(&self_ref, guard)
    }

    /// Return the Rust dirstate map backing a Python `dirstate` object
    ///
    /// This reaches into the private attributes of the Python dirstate, so
    /// that Python callers can pass the dirstate itself.
    pub fn from_py_dirstate<'py>(
        dirstate: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        Ok(dirstate.getattr("_map")?.getattr("_map")?.cast_into::<Self>()?)
    }

    pub fn with_inner_write<'py, T>(
        slf: &Bound<'py, Self>,
        f: impl FnOnce(
            &PyRef<'py, Self>,
            RwLockWriteGuard<OwningDirstateMap>,
        ) -> PyResult<T>,
    ) -> PyResult<T> {
        let self_ref = slf.borrow();
        // Safety: the owner is the right one. We will anyway
        // not actually `share` it.
        let shareable_ref = unsafe { self_ref.inner.borrow_with_owner(slf) };
        let guard = shareable_ref.try_write().map_err(map_try_lock_error)?;
        f(&self_ref, guard)
    }
}

#[pyclass]
pub struct DirstateIdentity {
    #[allow(dead_code)]
    inner: CoreDirstateIdentity,
}

#[pymethods]
impl DirstateIdentity {
    #[new]
    #[allow(clippy::too_many_arguments)]
    fn new(
        mode: u32,
        dev: u64,
        ino: u64,
        nlink: u64,
        uid: u32,
        gid: u32,
        size: u64,
        mtime: i64,
        mtime_nsec: i64,
        ctime: i64,
        ctime_nsec: i64,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: CoreDirstateIdentity {
                mode,
                dev,
                ino,
                nlink,
                uid,
                gid,
                size,
                mtime,
                mtime_nsec,
                ctime,
                ctime_nsec,
            },
        })
    }
}
