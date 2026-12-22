//! Bindings for the `hg::revlog::manifest_dict` module provided by the
//! `hg-core` package.
//!
//! From Python, this will be seen as `mercurial.pyo3_rustext.manifest`

use std::sync::Mutex;
use std::sync::RwLockReadGuard;
use std::sync::RwLockWriteGuard;

use hg::Node;
use hg::matchers::Matcher;
use hg::revlog::RevlogError;
use hg::revlog::manifest::DecodedManifestEntry;
use hg::revlog::manifest::ManifestFlags;
use hg::revlog::manifest::manifest_delta;
use hg::revlog::manifest_dict::MAX_PATH_LENGTH;
use hg::revlog::manifest_dict::ManifestDict;
use hg::revlog::manifest_dict::ManifestDictDiffItem;
use hg::revlog::manifest_dict::ManifestDictIter;
use hg::revlog::manifest_dict::ManifestDictPathIter;
use hg::revlog::manifest_dict::ManifestError;
use hg::revlog::manifest_dict::ManifestMatcher;
use hg::revlog::manifest_dict::Walk;
use hg::utils::hg_path::HgPath;
use hg::utils::hg_path::HgPathBuf;
use pyo3::Bound;
use pyo3::IntoPyObject;
use pyo3::IntoPyObjectExt;
use pyo3::Py;
use pyo3::PyAny;
use pyo3::PyErr;
use pyo3::PyRef;
use pyo3::PyRefMut;
use pyo3::PyResult;
use pyo3::Python;
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::PyKeyError;
use pyo3::exceptions::PyTypeError;
use pyo3::exceptions::PyValueError;
use pyo3::pyclass;
use pyo3::pymethods;
use pyo3::types::PyAnyMethods;
use pyo3::types::PyBytes;
use pyo3::types::PyDict;
use pyo3::types::PyDictMethods;
use pyo3::types::PyList;
use pyo3::types::PyModule;
use pyo3::types::PyModuleMethods;
use pyo3::types::PySet;
use pyo3::types::PyTuple;
use pyo3_sharedref::PyShareable;
use pyo3_sharedref::py_shared_iterator;

use crate::dirstate::Dirs;
use crate::exceptions::FallbackError;
use crate::exceptions::map_try_lock_error;
use crate::matchers::extract_matcher;
use crate::path::paths_pyiter_collect;
use crate::utils::HgPyErrExt;
use crate::utils::PyBytesDeref;
use crate::utils::is_byte_array;
use crate::utils::new_submodule;
use crate::utils::with_pybytes_buffer;

/// PyO3 wrapper class for [`ManifestDict`].
#[pyclass(name = "ManifestDict", mapping, frozen)]
struct PyManifestDict {
    inner: PyShareable<ManifestDict>,
    /// The `bytes` holding the text, so that `text` hands back the same
    /// object instead of copying. Cleared by every change.
    text: Mutex<Option<Py<PyBytes>>>,
}

#[pymethods]
impl PyManifestDict {
    #[new]
    #[pyo3(signature = (nodelen, data = None))]
    fn new(
        py: Python<'_>,
        nodelen: usize,
        data: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut text = None;
        let manifest_dict = match data {
            None => ManifestDict::new(nodelen, Vec::new()),
            // Borrow if it's `bytes`, but make a copy for any other type,
            // since it could change underneath us.
            Some(data) => match data.cast::<PyBytes>() {
                Ok(bytes) => {
                    let bytes = bytes.clone().unbind();
                    // `text` hands it back until the manifest changes.
                    text = Some(bytes.clone_ref(py));
                    ManifestDict::new(nodelen, PyBytesDeref::new(py, bytes))
                }
                Err(_) => ManifestDict::new(
                    nodelen,
                    PyBuffer::<u8>::get(data)?.to_vec(py)?,
                ),
            },
        }
        .map_err(|e| {
            PyValueError::new_err(match e {
                ManifestError::UnsupportedNodeLength(length) => {
                    format!("Unsupported node length ({length} bytes).")
                }
                ManifestError::NoTrailingNewline => {
                    "Manifest did not end in a newline.".to_string()
                }
                ManifestError::InvalidLine => {
                    "Invalid manifest line.".to_string()
                }
                ManifestError::EmptyPath => {
                    "Manifest had an entry with a zero-length filename."
                        .to_string()
                }
                ManifestError::LineTooShort(length) => {
                    format!(
                        "Manifest had implausibly-short line ({length} bytes)."
                    )
                }
                ManifestError::PathTooLong(length) => {
                    format!("Manifest had a path of {length} bytes.")
                }
                ManifestError::NotSorted => {
                    "Manifest lines not in sorted order.".to_string()
                }
            })
        })?;
        Ok(Self { inner: manifest_dict.into(), text: Mutex::new(text) })
    }

    fn __len__(slf: &Bound<'_, Self>) -> PyResult<usize> {
        Self::with_inner_read(slf, |_self_ref, inner| Ok(inner.len()))
    }

    fn __bool__(slf: &Bound<'_, Self>) -> PyResult<bool> {
        Self::with_inner_read(slf, |_self_ref, inner| Ok(!inner.is_empty()))
    }

    fn __contains__(
        slf: &Bound<'_, Self>,
        key: &Bound<'_, PyAny>,
    ) -> PyResult<bool> {
        // Like the C implementation, keys that are not bytes are absent.
        let Ok(key) = key.extract::<&[u8]>() else {
            return Ok(false);
        };
        Self::with_inner_read(slf, |_self_ref, inner| {
            Ok(inner.contains(HgPath::new(key)))
        })
    }

    fn __iter__(slf: &Bound<'_, Self>) -> PyResult<PyPathIter> {
        PyPathIter::new(slf)
    }

    fn iterkeys(slf: &Bound<'_, Self>) -> PyResult<PyPathIter> {
        PyPathIter::new(slf)
    }

    fn iterentries(slf: &Bound<'_, Self>) -> PyResult<PyTupleIter> {
        PyTupleIter::new(slf)
    }

    /// Returns an iterator over `(path, node)` pairs.
    fn items(slf: &Bound<'_, Self>) -> PyResult<PyItemIter> {
        PyItemIter::new(slf)
    }

    /// Same as [`Self::items`], for callers that use the Python 2 name.
    fn iteritems(slf: &Bound<'_, Self>) -> PyResult<PyItemIter> {
        PyItemIter::new(slf)
    }

    /// Returns the list of paths in the manifest.
    fn keys(slf: &Bound<'_, Self>, py: Python<'_>) -> PyResult<Py<PyList>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let keys: Vec<_> = inner
                .iter_paths()
                .map(|p| PyBytes::new(py, p.as_bytes()))
                .collect();
            Ok(PyList::new(py, keys)?.unbind())
        })
    }

    /// Returns the node for `key`, raising `KeyError` if it is absent.
    fn __getitem__(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        key: &[u8],
    ) -> PyResult<Py<PyBytes>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let entry = Self::get_entry(py, &inner, key)?;
            Ok(PyBytes::new(py, entry.node.as_bytes()).unbind())
        })
    }

    /// Returns the `(node, flags)` for `key`, raising `KeyError` if absent.
    fn find(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        key: &[u8],
    ) -> PyResult<Py<PyTuple>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let entry = Self::get_entry(py, &inner, key)?;
            Ok(node_and_flags(py, &entry)?.unbind())
        })
    }

    /// Returns the node for `key`, or `default` if it is absent.
    #[pyo3(signature = (key, default = None))]
    fn get<'py>(
        slf: &Bound<'py, Self>,
        py: Python<'py>,
        key: &[u8],
        default: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            match inner.get(HgPath::new(key)).into_pyerr(py)? {
                Some(entry) => {
                    Ok(PyBytes::new(py, entry.node.as_bytes()).into_any())
                }
                None => Ok(match default {
                    Some(default) => default,
                    None => py.None().into_bound(py),
                }),
            }
        })
    }

    /// Returns the flags for `key`, or empty if it is absent.
    fn flags(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        key: &[u8],
    ) -> PyResult<Py<PyBytes>> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            let flags = inner.flags(HgPath::new(key));
            Ok(PyBytes::new(py, flags.as_bytes()).unbind())
        })
    }

    /// Maps `key` to `node` and `flags`.
    fn set(
        slf: &Bound<'_, Self>,
        key: &[u8],
        node: &[u8],
        flags: &[u8],
    ) -> PyResult<()> {
        let path = extract_path(key)?;
        let node = extract_node(node)?;
        let flags = extract_flags(flags)?;
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            let _ = inner.set(path, node, flags);
            Ok(())
        })
    }

    /// Sets the flags for `key`, raising `KeyError` if it is absent.
    fn setflag(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        key: &[u8],
        flag: &[u8],
    ) -> PyResult<()> {
        let flags = match extract_flags(flag) {
            Ok(flags) => flags,
            // The message matches the one in mercurial/manifest.py.
            Err(_) => {
                return Err(PyTypeError::new_err("Invalid manifest flag set."));
            }
        };
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            if !inner.set_flags(HgPath::new(key), flags).into_pyerr(py)? {
                return Err(PyKeyError::new_err(key.to_vec()));
            }
            Ok(())
        })
    }

    /// Maps `key` to `node`, keeping the flags it already had.
    fn __setitem__(
        slf: &Bound<'_, Self>,
        key: &[u8],
        node: &[u8],
    ) -> PyResult<()> {
        let path = extract_path(key)?;
        let node = extract_node(node)?;
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            let _ = inner.set_node(path, node);
            Ok(())
        })
    }

    /// Removes `key`, raising `KeyError` if it is absent.
    fn __delitem__(slf: &Bound<'_, Self>, key: &[u8]) -> PyResult<()> {
        Self::with_inner_write(slf, |_self_ref, mut inner| {
            if !inner.remove(HgPath::new(key)) {
                return Err(PyKeyError::new_err(key.to_vec()));
            }
            Ok(())
        })
    }

    /// Returns a copy of the directories that contain the manifest's paths,
    /// because [`Dirs`] owns its multiset.
    fn dirs(slf: &Bound<'_, Self>, py: Python<'_>) -> PyResult<Dirs> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            Ok(Dirs::from_multiset(inner.dirs().into_pyerr(py)?.clone()))
        })
    }

    /// Returns true if `dir` contains any of the manifest's paths.
    fn hasdir(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        dir: &[u8],
    ) -> PyResult<bool> {
        Self::with_inner_read(slf, |_self_ref, inner| {
            inner.has_dir(HgPath::new(dir)).into_pyerr(py)
        })
    }

    fn text(slf: &Bound<'_, Self>) -> PyResult<Py<PyBytes>> {
        Self::with_inner_write(slf, |self_ref, mut inner| {
            self_ref.text_inner(slf.py(), &mut inner)
        })
    }

    /// Returns this manifest's text along with a revlog delta from `base` to
    /// it.
    ///
    /// `changes` is unused: we diff the two texts instead, which gives the
    /// same delta. The whole text has to be written either way.
    fn fastdelta<'py>(
        slf: &Bound<'py, Self>,
        py: Python<'py>,
        base: &Bound<'py, PyAny>,
        changes: &Bound<'py, PyAny>,
    ) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
        let _ = changes;
        Self::with_inner_write(slf, |self_ref, mut inner| {
            let text = self_ref.text_inner(py, &mut inner)?;
            let delta = delta_from_base(base, text.as_bytes(py))?;
            Ok((text, PyBytes::new(py, &delta).unbind()))
        })
    }

    fn copy(slf: &Bound<'_, Self>) -> PyResult<PyManifestDict> {
        Self::with_inner_read(slf, |self_ref, inner| {
            let text = self_ref.cached_text(slf.py());
            Ok(Self { inner: inner.clone().into(), text: Mutex::new(text) })
        })
    }

    /// Returns the differences from this manifest to `m2` as a dict. If
    /// `match` is given, only entries it matches are compared. If `clean` is
    /// true, entries that are the same in both are included with a value of
    /// `None`.
    #[pyo3(signature = (m2, r#match = None, clean = false))]
    fn diff(
        slf: &Bound<'_, Self>,
        m2: &Bound<'_, Self>,
        r#match: Option<&Bound<'_, PyAny>>,
        clean: bool,
    ) -> PyResult<Py<PyDict>> {
        Self::with_two_inner_read(slf, m2, |inner, inner2| {
            let Some(r#match) = r#match else {
                return Self::diff_inner(slf.py(), inner, inner2, clean);
            };
            let matcher = PyManifestMatcher::new(r#match)?;
            let m1 = inner.matching(&matcher)?;
            let m2 = inner2.matching(&matcher)?;
            Self::diff_inner(slf.py(), &m1, &m2, clean)
        })
    }

    /// Returns a copy containing only entries that `match` matches.
    #[pyo3(name = "_matches")]
    fn matches(
        slf: &Bound<'_, Self>,
        r#match: &Bound<'_, PyAny>,
    ) -> PyResult<PyManifestDict> {
        let matcher = PyManifestMatcher::new(r#match)?;
        Self::with_inner_read(slf, |_self_ref, inner| {
            let inner = inner.matching(&matcher)?;
            Ok(Self { inner: inner.into(), text: Mutex::new(None) })
        })
    }

    /// Returns an iterator over the manifest's paths that `match` matches.
    /// Paths that `match` names but the manifest has neither as files nor as
    /// directories are reported with `match.bad` once the iterator is
    /// exhausted.
    fn walk<'py>(
        slf: &Bound<'py, Self>,
        py: Python<'py>,
        r#match: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let matcher = PyManifestMatcher::new(r#match)?;
        let walk = Self::with_inner_read(slf, |_self_ref, inner| {
            let Walk::Paths { matched, unseen } = inner.walk(&matcher)? else {
                return Ok(None);
            };
            let mut missing = Vec::new();
            for path in unseen {
                if !inner.has_dir(&path).into_pyerr(py)? {
                    missing.push(path);
                }
            }
            Ok(Some((matched, missing)))
        })?;
        let Some((matched, missing)) = walk else {
            // Iterate lazily so that a large manifest's paths are not all in
            // memory at once.
            return PyPathIter::new(slf)?.into_bound_py_any(py);
        };
        let missing = Some((matcher, missing));
        PyWalkIter { matched: matched.into_iter(), missing }
            .into_bound_py_any(py)
    }

    /// Returns the set of paths in this manifest that are not in `m2`.
    #[pyo3(signature = (m2, r#match = None))]
    fn filesnotin<'py>(
        slf: &Bound<'py, Self>,
        py: Python<'py>,
        m2: &Bound<'py, Self>,
        r#match: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PySet>> {
        let files = Self::with_two_inner_read(slf, m2, |inner, inner2| {
            Ok(match r#match {
                Some(r#match) => {
                    let matcher = PyManifestMatcher::new(r#match)?;
                    inner.files_not_in_matching(inner2, &matcher)?
                }
                None => inner.files_not_in(inner2),
            })
        })?;
        let files = files.iter().map(|f| PyBytes::new(py, f.as_bytes()));
        PySet::new(py, files)
    }
}

impl PyManifestDict {
    /// Helper to get read-only access to [`Self::inner`].
    fn with_inner_read<T, F>(slf: &Bound<'_, Self>, f: F) -> PyResult<T>
    where
        F: FnOnce(&Self, RwLockReadGuard<ManifestDict>) -> PyResult<T>,
    {
        let self_ref = slf.get();
        // Safety: We are the owner.
        let shareable_ref = unsafe { self_ref.inner.borrow_with_owner(slf) };
        let guard = shareable_ref.try_read().map_err(map_try_lock_error)?;
        f(self_ref, guard)
    }

    /// Returns the manifest text, writing it into a new `bytes` if the
    /// manifest has changed since the last call.
    fn text_inner(
        &self,
        py: Python<'_>,
        inner: &mut ManifestDict,
    ) -> PyResult<Py<PyBytes>> {
        if let Some(text) = self.cached_text(py) {
            return Ok(text);
        }
        let text = match inner.clean_text() {
            Some(text) => PyBytes::new(py, text).unbind(),
            // Write the text straight into the `bytes` so that it is only
            // written once, and let the manifest go on borrowing from it.
            None => {
                let mut lines = None;
                let text =
                    with_pybytes_buffer(py, inner.text_len(), |buffer| {
                        lines = Some(inner.write_text(buffer));
                        Ok(())
                    })
                    .into_pyerr(py)?;
                let lines = lines.expect("the closure ran");
                let data = PyBytesDeref::new(py, text.clone_ref(py));
                inner.adopt_text(data, lines);
                text
            }
        };
        *self
            .text
            .lock()
            .expect("nothing panics while holding the text lock") =
            Some(text.clone_ref(py));
        Ok(text)
    }

    /// Returns the cached text, if the manifest has not changed since it was
    /// cached.
    fn cached_text(&self, py: Python<'_>) -> Option<Py<PyBytes>> {
        let cache = self
            .text
            .lock()
            .expect("nothing panics while holding the text lock");
        cache.as_ref().map(|text| text.clone_ref(py))
    }

    /// Helper to get read-write access to [`Self::inner`].
    fn with_inner_write<T, F>(slf: &Bound<'_, Self>, f: F) -> PyResult<T>
    where
        F: FnOnce(&Self, RwLockWriteGuard<ManifestDict>) -> PyResult<T>,
    {
        let self_ref = slf.get();
        // Safety: We are the owner.
        let shareable_ref = unsafe { self_ref.inner.borrow_with_owner(slf) };
        let result = {
            let guard =
                shareable_ref.try_write().map_err(map_try_lock_error)?;
            f(self_ref, guard)
        };
        // Any change to the manifest makes it dirty, which makes the
        // cached text stale.
        let dirty = shareable_ref.try_read().map_err(map_try_lock_error)?;
        if dirty.is_dirty() {
            *self_ref
                .text
                .lock()
                .expect("nothing panics while holding the text lock") = None;
        }
        result
    }

    /// Helper to get read-only access to the [`Self::inner`] of two
    /// manifests, which can be the same object.
    fn with_two_inner_read<'py, T, F>(
        slf: &Bound<'py, Self>,
        other: &Bound<'py, Self>,
        f: F,
    ) -> PyResult<T>
    where
        F: FnOnce(&ManifestDict, &ManifestDict) -> PyResult<T>,
    {
        Self::with_inner_read(slf, |_self_ref, inner| {
            // Avoid trying to take the same lock again.
            if slf.is(other) {
                return f(&inner, &inner);
            }
            Self::with_inner_read(other, |_other_ref, inner2| {
                f(&inner, &inner2)
            })
        })
    }

    /// Looks up `key`, raising `KeyError` if it is not in the manifest.
    fn get_entry<'a>(
        py: Python<'_>,
        inner: &'a ManifestDict,
        key: &[u8],
    ) -> PyResult<DecodedManifestEntry<'a>> {
        inner
            .get(HgPath::new(key))
            .into_pyerr(py)?
            .ok_or_else(|| PyKeyError::new_err(key.to_vec()))
    }

    /// Builds the dict for [`Self::diff`].
    fn diff_inner(
        py: Python<'_>,
        m1: &ManifestDict,
        m2: &ManifestDict,
        clean: bool,
    ) -> PyResult<Py<PyDict>> {
        use ManifestDictDiffItem::*;
        let dict = PyDict::new(py);
        let absent =
            (py.None(), PyBytes::new(py, ManifestFlags::EMPTY.as_bytes()))
                .into_pyobject(py)?;
        for item in m1.diff(m2, clean) {
            let (path, value) = match item.into_pyerr(py)? {
                Removed(entry) => {
                    let left = node_and_flags(py, &entry)?;
                    let value = (left, absent.clone()).into_pyobject(py)?;
                    (entry.path, value.into_any())
                }
                Added(entry) => {
                    let right = node_and_flags(py, &entry)?;
                    let value = (absent.clone(), right).into_pyobject(py)?;
                    (entry.path, value.into_any())
                }
                Changed(left_entry, right_entry) => {
                    let left = node_and_flags(py, &left_entry)?;
                    let right = node_and_flags(py, &right_entry)?;
                    let value = (left, right).into_pyobject(py)?;
                    (left_entry.path, value.into_any())
                }
                Clean(path) => (path, py.None().into_bound(py)),
            };
            dict.set_item(PyBytes::new(py, path.as_bytes()), value)?;
        }
        Ok(dict.unbind())
    }
}

py_shared_iterator!(
    // Safety: the functions convert the items to new Python objects
    unsafe PyPathIter,
    PyBytes,
    PyManifestDict,
    inner,
    ManifestDictPathIter<'static>,
    |manifest_dict| manifest_dict.iter_paths(),
    convert_path_iter_item
);

fn convert_path_iter_item(
    py: Python,
    path: &HgPath,
) -> PyResult<Option<Py<PyBytes>>> {
    Ok(Some(PyBytes::new(py, path.as_bytes()).unbind()))
}

py_shared_iterator!(
    // Safety: the functions convert the items to new Python objects
    unsafe PyTupleIter,
    PyTuple,
    PyManifestDict,
    inner,
    ManifestDictIter<'static>,
    |manifest_dict| manifest_dict.iter(),
    convert_tuple_iter_item
);

fn convert_tuple_iter_item(
    py: Python,
    item: Result<DecodedManifestEntry<'_>, RevlogError>,
) -> PyResult<Option<Py<PyTuple>>> {
    let entry = item.into_pyerr(py)?;
    let tuple = (
        PyBytes::new(py, entry.path.as_bytes()),
        PyBytes::new(py, entry.node.as_bytes()),
        PyBytes::new(py, entry.flags.as_bytes()),
    );
    Ok(Some(tuple.into_pyobject(py)?.unbind()))
}

py_shared_iterator!(
    // Safety: the functions convert the items to new Python objects
    unsafe PyItemIter,
    PyTuple,
    PyManifestDict,
    inner,
    ManifestDictIter<'static>,
    |manifest_dict| manifest_dict.iter(),
    convert_item_iter_item
);

/// Converts an entry to the `(path, node)` pair that [`PyItemIter`] yields.
fn convert_item_iter_item(
    py: Python,
    item: Result<DecodedManifestEntry<'_>, RevlogError>,
) -> PyResult<Option<Py<PyTuple>>> {
    let entry = item.into_pyerr(py)?;
    let tuple = (
        PyBytes::new(py, entry.path.as_bytes()),
        PyBytes::new(py, entry.node.as_bytes()),
    );
    Ok(Some(tuple.into_pyobject(py)?.unbind()))
}

/// Adapts a Python matcher object to [`ManifestMatcher`].
struct PyManifestMatcher {
    /// The Python matcher object.
    matcher: Py<PyAny>,
    /// A Rust equivalent of [`Self::matcher`], if there is one. It avoids
    /// calling into Python for every path in the manifest.
    rust: Option<Box<dyn Matcher + Send>>,
}

impl PyManifestMatcher {
    /// Wraps the Python matcher object `matcher`, along with its Rust
    /// equivalent if there is one.
    fn new(matcher: &Bound<'_, PyAny>) -> PyResult<Self> {
        let rust = match extract_matcher(matcher) {
            Ok(rust) => Some(rust),
            // Other errors, like interrupts, must reach the caller.
            Err(err) if err.is_instance_of::<FallbackError>(matcher.py()) => {
                None
            }
            Err(err) => return Err(err),
        };
        Ok(Self { matcher: matcher.clone().unbind(), rust })
    }

    /// Calls the no-argument method `name` and converts the result to a bool.
    fn call_bool(&self, name: &str) -> PyResult<bool> {
        Python::attach(|py| self.matcher.call_method0(py, name)?.is_truthy(py))
    }

    /// Tells the matcher that it names `path` but the manifest does not have
    /// it, either as a file or as a directory.
    fn bad(&self, py: Python<'_>, path: &HgPath) -> PyResult<()> {
        let path = PyBytes::new(py, path.as_bytes());
        self.matcher.call_method1(py, "bad", (path, py.None()))?;
        Ok(())
    }
}

impl ManifestMatcher for PyManifestMatcher {
    type Error = PyErr;

    fn always(&self) -> PyResult<bool> {
        self.call_bool("always")
    }

    fn is_exact(&self) -> PyResult<bool> {
        self.call_bool("isexact")
    }

    fn is_prefix(&self) -> PyResult<bool> {
        self.call_bool("prefix")
    }

    fn files(&self) -> PyResult<Vec<HgPathBuf>> {
        Python::attach(|py| {
            let files = self.matcher.call_method0(py, "files")?;
            paths_pyiter_collect(files.bind(py))
        })
    }

    fn matches(&self, path: &HgPath) -> PyResult<bool> {
        if let Some(matcher) = &self.rust {
            return Ok(matcher.matches(path));
        }
        Python::attach(|py| {
            let arg = PyBytes::new(py, path.as_bytes());
            self.matcher.call1(py, (arg,))?.is_truthy(py)
        })
    }
}

/// Iterator over the paths of a manifest that a matcher matches, from
/// [`PyManifestDict::walk`].
#[pyclass]
struct PyWalkIter {
    /// The matched paths left to yield.
    matched: std::vec::IntoIter<HgPathBuf>,
    /// The matcher, and the paths it names that the manifest has neither as
    /// files nor as directories, to report once [`Self::matched`] is
    /// exhausted.
    missing: Option<(PyManifestMatcher, Vec<HgPathBuf>)>,
}

#[pymethods]
impl PyWalkIter {
    fn __iter__(slf: Bound<'_, Self>) -> Bound<'_, Self> {
        slf
    }

    fn __next__(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
    ) -> PyResult<Option<Py<PyBytes>>> {
        let mut iter = slf.borrow_mut();
        if let Some(path) = iter.matched.next() {
            return Ok(Some(PyBytes::new(py, path.as_bytes()).unbind()));
        }
        // Report the missing paths only now that the matched ones are out,
        // because commands print the two in that order. Take them so that it
        // only happens once.
        let missing = iter.missing.take();
        drop(iter);
        if let Some((matcher, missing)) = missing {
            for path in &missing {
                matcher.bad(py, path)?;
            }
        }
        Ok(None)
    }
}

/// Returns a revlog delta from `base`, read through the buffer protocol, to
/// `text`.
///
/// Unlike [`crate::utils::take_buffer_with_slice`], this also accepts writable
/// buffers such as `bytearray`.
fn delta_from_base(base: &Bound<'_, PyAny>, text: &[u8]) -> PyResult<Vec<u8>> {
    let buffer = PyBuffer::<u8>::get(base)?;
    if !is_byte_array(&buffer) {
        return Err(PyValueError::new_err(
            "buffer has an invalid memory representation",
        ));
    }
    // Safety: `is_byte_array` makes this a contiguous array of bytes, and
    // `buffer` keeps it alive for as long as the slice. `manifest_delta` is in
    // hg-core, which does not depend on PyO3, so it can neither run Python
    // code nor release the GIL: nothing can write to the buffer while it is
    // borrowed.
    let delta = unsafe {
        let base = std::slice::from_raw_parts(
            buffer.buf_ptr() as *const u8,
            buffer.item_count(),
        );
        manifest_delta(base, text)
    };
    Ok(delta)
}

/// Converts a Python filelog node to a [`Node`].
fn extract_node(node: &[u8]) -> PyResult<Node> {
    // The message matches the one in mercurial/cext/manifest.c.
    node.try_into().map_err(|_: std::array::TryFromSliceError| {
        PyTypeError::new_err("node must be a 20 bytes string")
    })
}

/// Converts Python manifest flags of length 0 or 1 to [`ManifestFlags`].
fn extract_flags(flags: &[u8]) -> PyResult<ManifestFlags> {
    // The messages, typo included, match the ones in
    // mercurial/cext/manifest.c.
    match *flags {
        [] => Ok(ManifestFlags::EMPTY),
        [byte] => ManifestFlags::from_byte(byte)
            .ok_or_else(|| PyTypeError::new_err("invalid manifest flag")),
        _ => Err(PyTypeError::new_err("flags must a 0 or 1 bytes string")),
    }
}

/// Returns the entry's node and flags as a Python tuple.
fn node_and_flags<'py>(
    py: Python<'py>,
    entry: &DecodedManifestEntry<'_>,
) -> PyResult<Bound<'py, PyTuple>> {
    let tuple = (
        PyBytes::new(py, entry.node.as_bytes()),
        PyBytes::new(py, entry.flags.as_bytes()),
    );
    tuple.into_pyobject(py)
}

pub fn init_module<'py>(
    py: Python<'py>,
    package: &str,
) -> PyResult<Bound<'py, PyModule>> {
    let m = new_submodule(py, package, "manifest")?;
    m.add_class::<PyManifestDict>()?;
    Ok(m)
}

/// Converts `key` to a path, raising `ValueError` if it is too long for a
/// manifest to hold.
fn extract_path(key: &[u8]) -> PyResult<&HgPath> {
    if key.len() > MAX_PATH_LENGTH {
        return Err(PyValueError::new_err(format!(
            "manifest path of {} bytes is longer than {MAX_PATH_LENGTH}",
            key.len()
        )));
    }
    Ok(HgPath::new(key))
}
