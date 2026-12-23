// dagops.rs
//
// Copyright 2024 Georges Racinet <georges.racinet@cloudcrane.io>
//
// This software may be used and distributed according to the terms of the
// GNU General Public License version 2 or any later version.

//! Bindings for the `hg::dagops` module provided by the
//! `hg-core` package.
//!
//! From Python, this will be seen as `mercurial.pyo3_rustext.dagop`
use hg::FastHashSet;
use hg::Revision;
use hg::dagops;
use pyo3::prelude::*;

use crate::exceptions::GraphError;
use crate::revision::PyRevision;
use crate::revision::rev_pyiter_collect;
use crate::utils::new_submodule;
use crate::utils::py_rust_index_to_graph;

/// Using the the `index_proxy`, return heads out of any Python iterable of
/// Revisions
///
/// This is the Rust counterpart for `mercurial.dagop.headrevs`
#[pyfunction]
pub fn headrevs(
    index_proxy: &Bound<'_, PyAny>,
    revs: &Bound<'_, PyAny>,
) -> PyResult<FastHashSet<PyRevision>> {
    let shared_idx = py_rust_index_to_graph(index_proxy)?;
    // Safety: the borrowed index does not outlive the borrow, which keeps
    // the index from being mutated while Python iterates `revs`.
    let index = unsafe { shared_idx.try_borrow(index_proxy.py())? };
    let mut as_set: FastHashSet<Revision> = rev_pyiter_collect(revs, &*index)?;
    dagops::retain_heads(&*index, &mut as_set)
        .map_err(|e| GraphError::from_hg(&e))?;
    Ok(as_set.into_iter().map(Into::into).collect())
}

/// Computes the rank, i.e. the number of ancestors including itself,
/// of a node represented by its parents.
///
/// Currently, the pure Rust index supports only the REVLOGV1 format, hence
/// the only possible return value is that the rank is unknown.
///
/// References:
/// - C implementation, function `index_fast_rank()`.
#[pyfunction]
pub fn rank(
    _index: &Bound<'_, PyAny>,
    _p1r: PyRevision,
    _p2r: PyRevision,
) -> PyResult<()> {
    Err(GraphError::from_hg(&hg::GraphErrorKind::InconsistentGraphData.into()))
}

pub fn init_module<'py>(
    py: Python<'py>,
    package: &str,
) -> PyResult<Bound<'py, PyModule>> {
    let m = new_submodule(py, package, "dagop")?;
    m.add_function(wrap_pyfunction!(headrevs, &m)?)?;
    m.add_function(wrap_pyfunction!(rank, &m)?)?;
    Ok(m)
}
