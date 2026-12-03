// update.rs
//
// Copyright 2025 Mercurial developers
//
// This software may be used and distributed according to the terms of the
// GNU General Public License version 2 or any later version.

//! Bindings for the `hg::update` module provided by the
//! `hg-core` package.
//!
//! From Python, this will be seen as `mercurial.pyo3_rustext.update`
use std::collections::HashMap;

use hg::BaseRevision;
use hg::Revision;
use hg::progress::HgProgressBar;
use hg::progress::Progress;
use hg::update::AuditWriteWindow;
use hg::update::FileConflictConfig;
use hg::update::UpdateConfig;
use hg::update::update_from_clean as core_update_from_clean;
use hg::update::update_from_null as core_update_from_null;
use hg::warnings::HgWarningContext;
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use pyo3::types::PyDict;

use crate::dirstate::DirstateMap;
use crate::exceptions::FallbackError;
use crate::repo::repo_from_path;
use crate::utils::HgPyErrExt;
use crate::utils::PyBytesDeref;
use crate::utils::handle_warnings;
use crate::utils::new_submodule;
use crate::utils::with_sigint_wrapper;

/// Convert the parsed Python ``devel.sync.vfs.audit-write-window.*`` mapping
/// (``{written path: {sub-option: value}}``) into the core representation.
fn extract_audit_write_windows(
    windows: Option<Bound<'_, PyDict>>,
) -> PyResult<HashMap<Vec<u8>, AuditWriteWindow>> {
    let mut result = HashMap::new();
    let Some(windows) = windows else {
        return Ok(result);
    };
    for (path, sub) in windows.iter() {
        let path: Vec<u8> = path.extract()?;
        let sub = sub.cast_into::<PyDict>()?;
        let mut window = AuditWriteWindow::default();
        for (key, value) in sub.iter() {
            let key: Vec<u8> = key.extract()?;
            match key.as_slice() {
                b"post-audit-touch" => {
                    window.post_audit_touch = Some(value.extract()?)
                }
                b"post-audit-wait" => {
                    window.post_audit_wait = Some(value.extract()?)
                }
                b"post-audit-wait.non-fatal" => {
                    window.post_audit_wait_non_fatal = value.extract()?
                }
                b"post-write-touch" => {
                    window.post_write_touch = Some(value.extract()?)
                }
                _ => {}
            }
        }
        result.insert(path, window);
    }
    Ok(result)
}

/// See [`core_update_from_null`].
#[pyfunction]
#[pyo3(signature = (
    repo_path,
    to,
    dirstate,
    num_cpus,
    force_workers,
    audit_write_windows,
    on_warnings,
    devel_abort_dirstate,
    ignored_conflict,
    unknown_conflict,
))]
#[allow(clippy::too_many_arguments)]
pub fn update_from_null(
    repo_path: &Bound<'_, PyBytes>,
    to: BaseRevision,
    dirstate: &Bound<'_, PyAny>,
    num_cpus: Option<usize>,
    force_workers: bool,
    audit_write_windows: Option<Bound<'_, PyDict>>,
    on_warnings: Py<PyAny>,
    devel_abort_dirstate: bool,
    ignored_conflict: &Bound<'_, PyBytes>,
    unknown_conflict: &Bound<'_, PyBytes>,
) -> PyResult<usize> {
    tracing::debug!("Using update from null fastpath");
    let repo = repo_from_path(repo_path)?;
    let progress: &dyn Progress = &HgProgressBar::new("updating");

    let py = repo_path.py();
    let ignored_conflict = FileConflictConfig::new(
        "merge.checkignored",
        Some(&String::from_utf8_lossy(ignored_conflict.as_bytes())),
    )
    .into_pyerr(py)?;
    let unknown_conflict = FileConflictConfig::new(
        "merge.checkunknown",
        Some(&String::from_utf8_lossy(unknown_conflict.as_bytes())),
    )
    .into_pyerr(py)?;
    let update_config = UpdateConfig {
        workers: num_cpus,
        force_workers,
        audit_write_windows: extract_audit_write_windows(audit_write_windows)?,
        remove_empty_dirs: false,
        devel_abort_dirstate,
        orig_backup_path: None,
        atomic_file: false,
        ignored_conflict,
        unknown_conflict,
    };

    let warning_context = HgWarningContext::new();
    let dirstate_map = DirstateMap::from_py_dirstate(dirstate)?;
    DirstateMap::with_inner_write(&dirstate_map, |_inner, mut dirstate| {
        let res = with_sigint_wrapper(py, || {
            core_update_from_null(
                &repo,
                to.into(),
                &mut dirstate,
                progress,
                &update_config,
                warning_context.sender(),
            )
            .map(|stats| stats.updated)
        });
        // Handle warnings even in case of an error
        handle_warnings(
            py,
            warning_context,
            repo.working_directory_path(),
            on_warnings,
        )?;

        let updated = res?.into_pyerr(py)?;

        Ok(updated)
    })
}

#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature = (
    repo_path,
    dirstate,
    wc_manifest,
    target_rev,
    target_manifest,
    num_cpus,
    force_workers,
    audit_write_windows,
    remove_empty_dirs,
    devel_abort_dirstate,
    orig_backup_path,
    atomic_file,
    on_warnings,
    ignored_conflict,
    unknown_conflict,
))]
pub fn update_from_clean(
    repo_path: &Bound<'_, PyBytes>,
    dirstate: &Bound<'_, PyAny>,
    wc_manifest: &Bound<'_, PyAny>,
    target_rev: BaseRevision,
    target_manifest: &Bound<'_, PyAny>,
    num_cpus: Option<usize>,
    force_workers: bool,
    audit_write_windows: Option<Bound<'_, PyDict>>,
    remove_empty_dirs: bool,
    devel_abort_dirstate: bool,
    orig_backup_path: Option<&[u8]>,
    atomic_file: bool,
    on_warnings: Py<PyAny>,
    ignored_conflict: &Bound<'_, PyBytes>,
    unknown_conflict: &Bound<'_, PyBytes>,
) -> PyResult<(usize, usize, usize, usize, usize)> {
    tracing::debug!("Using update from clean fastpath");
    let repo = repo_from_path(repo_path)?;
    let progress: &dyn Progress = &HgProgressBar::new("updating");
    let py = repo_path.py();
    let ignored_conflict = FileConflictConfig::new(
        "merge.checkignored",
        Some(&String::from_utf8_lossy(ignored_conflict.as_bytes())),
    )
    .into_pyerr(py)?;
    let unknown_conflict = FileConflictConfig::new(
        "merge.checkunknown",
        Some(&String::from_utf8_lossy(unknown_conflict.as_bytes())),
    )
    .into_pyerr(py)?;
    let update_config = UpdateConfig {
        workers: num_cpus,
        force_workers,
        audit_write_windows: extract_audit_write_windows(audit_write_windows)?,
        remove_empty_dirs,
        devel_abort_dirstate,
        orig_backup_path: orig_backup_path.map(ToOwned::to_owned),
        atomic_file,
        ignored_conflict,
        unknown_conflict,
    };
    let warning_context = HgWarningContext::new();

    let wc_manifest_bytes =
        wc_manifest.call_method0("text")?.extract::<Py<PyBytes>>()?;

    let target_manifest_bytes =
        target_manifest.call_method0("text")?.extract::<Py<PyBytes>>()?;

    let dirstate_map = DirstateMap::from_py_dirstate(dirstate)?;
    DirstateMap::with_inner_write(&dirstate_map, |_inner, mut dirstate| {
        let res = with_sigint_wrapper(py, || {
            core_update_from_clean(
                &repo,
                &mut dirstate,
                Box::new(PyBytesDeref::new(py, wc_manifest_bytes)),
                // We assume that Python doesn't give the wrong revision
                Revision(target_rev),
                Box::new(PyBytesDeref::new(py, target_manifest_bytes)),
                progress,
                &update_config,
                warning_context.sender(),
            )
        });
        // Handle warnings even in case of an error
        handle_warnings(
            py,
            warning_context,
            repo.working_directory_path(),
            on_warnings,
        )?;

        let merge_stats = res?.into_pyerr(repo_path.py())?;

        Ok((
            merge_stats.added,
            merge_stats.updated,
            merge_stats.merged,
            merge_stats.removed,
            merge_stats.unresolved,
        ))
    })
}

pub fn init_module<'py>(
    py: Python<'py>,
    package: &str,
) -> PyResult<Bound<'py, PyModule>> {
    let m = new_submodule(py, package, "update")?;
    m.add("FallbackError", py.get_type::<FallbackError>())?;
    m.add_function(wrap_pyfunction!(update_from_null, &m)?)?;
    m.add_function(wrap_pyfunction!(update_from_clean, &m)?)?;
    Ok(m)
}
