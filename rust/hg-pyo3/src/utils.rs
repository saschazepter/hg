use std::path::Path;

use hg::error_display::hg_error_to_bytes;
use hg::error_display::hg_path_error_to_bytes;
use hg::error_display::io_error_to_bytes;
use hg::errors::HgBacktrace;
use hg::errors::HgError;
use hg::errors::HgIoError;
use hg::errors::IoErrorContext;
use hg::revlog::RevlogError;
use hg::revlog::inner_revlog::RevisionBuffer;
use hg::utils::docket::DocketError;
use hg::utils::docket::DocketErrorKind;
use hg::utils::files::get_bytes_from_path;
use hg::utils::hg_path::HgPathErrorKind;
use hg::warnings::HgWarningContext;
use hg::warnings::format::write_warning;
use pyo3::buffer::Element;
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::PyIOError;
use pyo3::exceptions::PyKeyboardInterrupt;
use pyo3::exceptions::PyValueError;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use pyo3::types::PyDict;
use pyo3::types::PyList;
use pyo3::types::PyMemoryView;
use pyo3_sharedref::SharedByPyObject;
use stable_deref_trait::StableDeref;

use crate::exceptions::FallbackError;
use crate::exceptions::lossy_string;
use crate::revlog::InnerRevlog;
use crate::revlog::PySharedIndex;

#[allow(unused)]
pub fn print_python_trace(py: Python) -> PyResult<Py<PyAny>> {
    eprintln!("===============================");
    eprintln!("Printing Python stack from Rust");
    eprintln!("===============================");
    let traceback = py.import("traceback")?;
    let sys = py.import("sys")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("file", sys.getattr("stderr")?)?;
    traceback.call_method("print_stack", (), Some(&kwargs)).map(|r| r.unbind())
}

/// Create the module, with `__package__` given from parent
///
/// According to PyO3 documentation, which links to
/// <https://github.com/PyO3/pyo3/issues/1517>, the convoluted write to
/// `sys.modules` has to be made.
pub(crate) fn new_submodule<'py>(
    py: Python<'py>,
    package_name: &str,
    name: &str,
) -> PyResult<Bound<'py, PyModule>> {
    let dotted_name = &format!("{}.{}", package_name, name);
    let m = PyModule::new(py, name)?;
    m.add("__package__", package_name)?;

    let sys = PyModule::import(py, "sys")?;
    // according to the doc, we could make a static PyString out of
    // "modules" with the `intern!` macro, but this is used only at
    // registration so it may not be worth the effort.
    let sys_modules: Bound<'_, PyDict> = sys.getattr("modules")?.extract()?;
    sys_modules.set_item(dotted_name, &m)?;
    // Example C code (see pyexpat.c and import.c) will "give away the
    // reference", but we won't because it will be consumed once the
    // Rust PyObject is dropped.
    Ok(m)
}

/// Retrieve the shared index wrapper (which contains the core index)
/// from the Python index proxy.
pub fn py_rust_index_to_graph(
    index_proxy: &Bound<'_, PyAny>,
) -> PyResult<SharedByPyObject<PySharedIndex>> {
    let py_irl = index_proxy.getattr("inner")?;
    let py_irl_ref = py_irl.cast::<InnerRevlog>()?.borrow();
    let shareable_irl = &py_irl_ref.irl;

    // Safety: the owner is the actual one and we do not leak any
    // internal reference.
    let index = unsafe {
        shareable_irl.try_share_map(&py_irl, |irl| (&irl.index).into())
    }?;
    Ok(index)
}

/// Error propagation for an [`SharedByPyObject`] wrapping a [`Result`]
///
/// It would be nice for [`SharedByPyObject`] to provide this directly as
/// a variant of the `map` method with a signature such as:
///
/// ```
///   unsafe fn map_or_err(&self,
///                        py: Python,
///                        f: impl FnOnce(T) -> Result(U, E),
///                        convert_err: impl FnOnce(E) -> PyErr)
/// ```
///
/// This would spare users of the `pyo3` crate the additional `unsafe` deref
/// to inspect the error and return it outside `SharedByPyObject`, and the
/// subsequent unwrapping that this function performs.
pub(crate) fn py_shared_or_map_err<T, E: std::fmt::Debug>(
    py: Python,
    leaked: SharedByPyObject<Result<T, E>>,
    convert_err: impl FnOnce(&E) -> PyErr,
) -> PyResult<SharedByPyObject<T>> {
    // Safety: we don't leak the "faked" reference out of `SharedByPyObject`
    if let Err(e) = &*unsafe { leaked.try_borrow(py)? } {
        return Err(convert_err(e));
    }
    // Safety: we don't leak the "faked" reference out of `SharedByPyObject`
    Ok(unsafe {
        leaked.map(py, |res| {
            res.expect("Error case should have already be treated")
        })
    })
}

/// Type shortcut for the kind of bytes slice trait objects that are used in
/// particular for mmap data
type BoxedBytesSlice =
    Box<dyn std::ops::Deref<Target = [u8]> + Send + Sync + 'static>;

/// Take a Python object backed by a Python buffer, and return the underlying
/// [`PyBuffer`] along with the Rust slice into said buffer.
///
/// The caller needs to make sure that the Python buffer is not freed before
/// the slice, otherwise we'd get a dangling pointer once the incoming
/// object is freed from Python side. This can be achieved by storing it a
/// Python object.
///
/// The typical use case is to extract mmap data to make it useable in the
/// constructs from the `hg` crate.
///
/// # Safety
///
/// The caller must make sure that the incoming Python object is kept around
/// for at least as long as the returned [`BoxedBytesSlice`].
// TODO in PyO3, we already get a reference with two lifetimes, and we
// could even take a `Borrowed<'a, 'py, T>`.
// So perhaps we could tie everything together with a lifetime so that is
// is, after all, safe, and this could be called something like `share_buffer`.
#[deny(unsafe_op_in_unsafe_fn)]
pub unsafe fn take_buffer_with_slice(
    data: &Bound<'_, PyAny>,
) -> PyResult<(PyBuffer<u8>, BoxedBytesSlice)> {
    let buf = PyBuffer::<u8>::get(data)?;
    let len = buf.item_count();

    // Build a slice from the buffer data
    let cbuf = buf.buf_ptr();
    let bytes = if is_byte_array(&buf) && buf.readonly() {
        unsafe { std::slice::from_raw_parts(cbuf as *const u8, len) }
    } else {
        return Err(PyValueError::new_err(
            "buffer has an invalid memory representation",
        ));
    };

    Ok((buf, Box::new(bytes)))
}

/// Checks that the memory exported by `data` cannot be modified by Python
/// code, so that it can stay borrowed while Python code runs.
///
/// The read-only flag of a buffer is not enough: a read-only `memoryview` of
/// a `bytearray` stays writable through the `bytearray`. We accept `bytes`
/// and `mmap.mmap` objects, possibly behind `memoryview` objects. An mmap can
/// still change if its file does, which we accept as for any mmap.
pub fn check_immutable_buffer(data: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = data.py();
    let mut exporter = data.clone();
    while let Ok(view) = exporter.cast::<PyMemoryView>() {
        exporter = view.getattr(intern!(py, "obj"))?;
    }
    let mmap_type = py.import("mmap")?.getattr("mmap")?;
    // Exact types: subclasses could export another object's buffer
    if exporter.is_exact_instance_of::<PyBytes>()
        || (exporter.get_type().is(&mmap_type)
            && PyBuffer::<u8>::get(&exporter)?.readonly())
    {
        Ok(())
    } else {
        Err(PyValueError::new_err("buffer must come from `bytes` or an mmap"))
    }
}

/// Returns true if `buf` is a one-dimensional, contiguous array of bytes, so
/// that its memory can be read as a `&[u8]`.
pub fn is_byte_array(buf: &PyBuffer<u8>) -> bool {
    std::mem::size_of::<u8>() == buf.item_size()
        && buf.is_c_contiguous()
        && u8::is_compatible_format(buf.format())
        && buf.dimensions() == 1
}

/// Takes an initialization function `init` which writes bytes to a
/// Python-backed buffer, to save on a (potentially large) memory allocation
/// and copy. If `init` fails to write the full expected length `len`, an error
/// is raised.
pub fn with_pybytes_buffer<F>(
    py: Python,
    len: usize,
    init: F,
) -> Result<Py<PyBytes>, hg::revlog::RevlogError>
where
    F: FnOnce(
        &mut dyn RevisionBuffer<Target = Py<PyBytes>>,
    ) -> Result<(), hg::revlog::RevlogError>,
{
    // Largely inspired by code in PyO3
    // https://pyo3.rs/main/doc/pyo3/types/struct.pybytes#method.new_bound_with
    unsafe {
        let pyptr = pyo3::ffi::PyBytes_FromStringAndSize(
            std::ptr::null(),
            len as pyo3::ffi::Py_ssize_t,
        );
        let pybytes = Bound::from_owned_ptr_or_err(py, pyptr)
            .map_err(|e| RevlogError::PythonIncompleteBuffer {
                backtrace: HgBacktrace::capture(),
                message: e.to_string(),
            })?
            .cast_into_unchecked();
        let buffer: *mut u8 = pyo3::ffi::PyBytes_AsString(pyptr).cast();
        debug_assert!(!buffer.is_null());
        let mut rev_buf = PyRevisionBuffer::new(pybytes.unbind(), buffer, len);
        // Initialise the bytestring in init
        // If init returns an Err, the buffer is deallocated by `pybytes`
        init(&mut rev_buf).map(|_| rev_buf.finish())
    }
}

/// Safe abstraction over a `PyBuffer` together with the `&[u8]` slice
/// that borrows it. Implements `Deref<Target = [u8]>`.
///
/// Calling `PyBuffer::data` requires a GIL marker but we want to access the
/// data in a thread that (ideally) does not need to acquire the GIL.
/// This type allows separating the call an the use.
///
/// It also enables using a (wrapped) `PyBuffer` in GIL-unaware generic code.
pub struct PyBufferDeref {
    #[allow(unused)]
    keep_alive: PyBuffer<u8>,

    /// Borrows the buffer inside `self.keep_alive`,
    /// but the borrow-checker cannot express self-referential structs.
    data: *const [u8],
}

#[deny(unsafe_op_in_unsafe_fn)]
/// Only safe if the buffers are read-only on the Pytho side
/// Marking this unsafe so we can think about it
unsafe fn get_buffer(buf: &PyBuffer<u8>) -> PyResult<*const [u8]> {
    let len = buf.item_count();

    // Build a slice from the mmap'ed buffer data
    let cbuf = buf.buf_ptr();
    let bytes = if std::mem::size_of::<u8>() == buf.item_size()
        && buf.readonly()
        && buf.is_c_contiguous()
        && u8::is_compatible_format(buf.format())
    {
        unsafe { std::slice::from_raw_parts(cbuf as *const u8, len) }
    } else {
        return Err(PyValueError::new_err(
            "Chunk buffer has an invalid memory representation",
        ));
    };
    Ok(bytes)
}

impl PyBufferDeref {
    pub fn new(buf: PyBuffer<u8>) -> PyResult<Self> {
        // Safety: the new value keeps `buf` alive as long as the slice.
        // Whether Python code can modify the buffer is up to the callers.
        Ok(Self { data: unsafe { get_buffer(&buf)? }, keep_alive: buf })
    }
}

impl std::ops::Deref for PyBufferDeref {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // Safety: the raw pointer is valid as long as the PyBuffer is still
        // alive, and the returned slice borrows `self`.
        unsafe { &*self.data }
    }
}

unsafe impl StableDeref for PyBufferDeref {}

#[allow(unused)]
fn static_assert_pybuffer_is_send() {
    #[allow(clippy::no_effect)]
    require_send::<PyBuffer<u8>>;
}

// Safety: PyBuffer is Send. Raw pointers are not by default,
// but here sending one to another thread is fine since we ensure it stays
// valid.
unsafe impl Send for PyBufferDeref {}

// Safety: PyBuffer is Sync, and the raw pointer is only used to read the
// buffer through `Deref`.
unsafe impl Sync for PyBufferDeref {}

/// Safe abstraction over a `PyBytes` together with the `&[u8]` slice
/// that borrows it. Implements `Deref<Target = [u8]>`.
///
/// Calling `PyBytes::data` requires a GIL marker but we want to access the
/// data in a thread that (ideally) does not need to acquire the GIL.
/// This type allows separating the call an the use.
///
/// It also enables using a (wrapped) `PyBytes` in GIL-unaware generic code.
pub struct PyBytesDeref {
    #[allow(unused)]
    keep_alive: Py<PyBytes>,

    /// Borrows the buffer inside `self.keep_alive`,
    /// but the borrow-checker cannot express self-referential structs.
    data: &'static [u8],
}

impl PyBytesDeref {
    pub fn new(py: Python, bytes: Py<PyBytes>) -> Self {
        let as_raw: *const [u8] = bytes.as_bytes(py);
        Self {
            // Safety: the raw pointer is valid as long as the PyBytes is still
            // alive, and the objecs owns it.
            data: unsafe { &*as_raw },
            keep_alive: bytes,
        }
    }

    #[allow(unused)]
    pub fn unwrap(self) -> Py<PyBytes> {
        self.keep_alive
    }
}

impl std::ops::Deref for PyBytesDeref {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.data
    }
}

unsafe impl StableDeref for PyBytesDeref {}

fn require_send<T: Send>() {}

#[allow(unused)]
fn static_assert_pybytes_is_send() {
    #[allow(clippy::no_effect)]
    require_send::<Py<PyBytes>>;
}

// Safety: `[Py<PyBytes>]` is Send. Raw pointers are not by default,
// but here sending one to another thread is fine since we ensure it stays
// valid.
unsafe impl Send for PyBytesDeref {}

/// Wrapper around a Python-provided buffer into which the revision contents
/// will be written. Done for speed in order to save a large allocation + copy.
struct PyRevisionBuffer {
    py_bytes: Py<PyBytes>,
    _buf: *mut u8,
    len: usize,
    current_buf: *mut u8,
    current_len: usize,
}

impl PyRevisionBuffer {
    /// # Safety
    ///
    /// `buf` should be the start of the allocated bytes of `bytes`, and `len`
    /// exactly the length of said allocated bytes.
    #[inline]
    unsafe fn new(bytes: Py<PyBytes>, buf: *mut u8, len: usize) -> Self {
        Self {
            py_bytes: bytes,
            _buf: buf,
            len,
            current_len: 0,
            current_buf: buf,
        }
    }

    /// Number of bytes that have been copied to. Will be different to the
    /// total allocated length of the buffer unless the revision is done being
    /// written.
    #[inline]
    fn current_len(&self) -> usize {
        self.current_len
    }
}

impl RevisionBuffer for PyRevisionBuffer {
    type Target = Py<PyBytes>;

    #[inline]
    fn extend_from_slice(&mut self, slice: &[u8]) {
        assert!(self.current_len + slice.len() <= self.len);
        unsafe {
            // We cannot use `copy_from_nonoverlapping` since it's *possible*
            // to create a slice from the same Python memory region using
            // [`PyBytesDeref`]. Probable that LLVM has an optimization anyway?
            self.current_buf.copy_from(slice.as_ptr(), slice.len());
            self.current_buf = self.current_buf.add(slice.len());
        }
        self.current_len += slice.len()
    }

    #[inline]
    fn finish(self) -> Self::Target {
        // catch unzeroed bytes before it becomes undefined behavior
        assert_eq!(
            self.current_len(),
            self.len,
            "not enough bytes read for revision"
        );
        self.py_bytes
    }
}

/// Extension trait to help with generic error conversions from hg-core to
/// Python.
pub(crate) trait HgPyErrExt<T> {
    fn into_pyerr(self, py: Python) -> PyResult<T>;
}

impl<T, E> HgPyErrExt<T> for Result<T, E>
where
    HgError: From<E>,
{
    fn into_pyerr(self, py: Python) -> PyResult<T> {
        self.map_err(|e| hg_err_to_py_err(py, e))
    }
}

/// An `OSError` like the one Python raises for the same failure, with the
/// error number, its description and the paths involved, so that callers can
/// catch subclasses like `FileNotFoundError`, and that `scmutil.callcatch`
/// reports it like Python's own.
fn io_error_to_py_err(py: Python<'_>, error: &HgIoError) -> PyErr {
    let HgIoError::IO { raw_os_error, kind, context, .. } = error else {
        // These are not errors from the OS, and only have a message, which
        // already has the `abort: ` prefix that Python adds
        let text = io_error_to_bytes(error);
        let message = text.strip_prefix(b"abort: ").unwrap_or(&text);
        return PyIOError::new_err((None::<i32>, lossy_string(message)));
    };
    let description = match raw_os_error {
        Some(errno) => py
            .import(intern!(py, "os"))
            .and_then(|os| os.getattr(intern!(py, "strerror")))
            .and_then(|strerror| strerror.call1((errno,)))
            .and_then(|description| description.extract::<String>())
            .expect("`os.strerror` describes any error number"),
        None => kind.to_string(),
    };
    let (path, other_path) = match context {
        IoErrorContext::ReadingMetadata(path)
        | IoErrorContext::ReadingFile(path)
        | IoErrorContext::WritingFile(path)
        | IoErrorContext::RemovingFile(path)
        | IoErrorContext::CanonicalizingPath(path) => (Some(path), None),
        IoErrorContext::RenamingFile { from, to }
        | IoErrorContext::CopyingFile { from, to } => (Some(from), Some(to)),
        IoErrorContext::CurrentDir | IoErrorContext::CurrentExe => (None, None),
    };
    // `OSError(errno, strerror, filename, winerror, filename2)`
    PyIOError::new_err((
        *raw_os_error,
        description,
        path.map(get_bytes_from_path),
        None::<i32>,
        other_path.map(get_bytes_from_path),
    ))
}

pub fn hg_err_to_py_err<E: Into<HgError>>(py: Python<'_>, e: E) -> PyErr {
    match e.into() {
        HgError::IO(error) => io_error_to_py_err(py, &error),
        // All pattern errors fall back, see below
        err if err.is_unsupported() && !matches!(err, HgError::Pattern(_)) => {
            FallbackError::new_err(lossy_string(&hg_error_to_bytes(&err)))
        }
        HgError::Docket(DocketError {
            kind: DocketErrorKind::ReadRace,
            ..
        }) => {
            unreachable!("must not surface to the user")
        }
        // Only directory multisets report this, and the C and Python ones
        // raise `ValueError` for it.
        HgError::Path(path_error)
            if matches!(
                path_error.kind,
                HgPathErrorKind::ConsecutiveSlashes { .. }
            ) =>
        {
            let msg = hg_path_error_to_bytes(&path_error, None);
            PyValueError::new_err(lossy_string(&msg))
        }
        HgError::Path(path_error) => {
            let msg =
                PyBytes::new(py, &hg_path_error_to_bytes(&path_error, None));
            let cls = py
                .import(intern!(py, "mercurial.error"))
                .and_then(|m| m.getattr(intern!(py, "InputError")))
                .expect("failed to import InputError");
            PyErr::from_value(
                cls.call1((msg,)).expect("initializing an InputError failed"),
            )
        }
        err @ HgError::Shape(_) => {
            let cls = py
                .import(intern!(py, "mercurial.error"))
                .and_then(|m| m.getattr(intern!(py, "ConfigError")))
                .expect("failed to import error.ConfigError");
            PyErr::from_value(
                cls.call1((hg_error_to_bytes(&err).as_slice(),))
                    .expect("initializing an error.ConfigError failed"),
            )
        }
        err @ HgError::Pattern(_) => {
            let string_err = lossy_string(&hg_error_to_bytes(&err));
            tracing::debug!("Rust status fallback, see trace-level logs");
            tracing::trace!("{}", string_err);
            FallbackError::new_err(string_err)
        }
        HgError::InterruptReceived => PyKeyboardInterrupt::new_err(()),
        e => {
            let cls = py
                .import(intern!(py, "mercurial.error"))
                .and_then(|m| match e.exit_code() {
                    hg::exit_codes::STATE_ERROR => {
                        m.getattr(intern!(py, "StateError"))
                    }
                    hg::exit_codes::CONFIG_ERROR_ABORT
                        if !matches!(e, HgError::ConfigValueParseError(_)) =>
                    {
                        m.getattr(intern!(py, "ConfigError"))
                    }
                    // TODO more errors
                    _ => m.getattr(intern!(py, "Abort")),
                })
                .expect("failed to import error.Abort");
            let kwargs = PyDict::new(py);
            if let Some(hint) = e.hint() {
                kwargs
                    .set_item(intern!(py, "hint"), hint.as_bytes())
                    .expect("setting the hint of an error.Abort failed");
            }
            PyErr::from_value(
                cls.call((hg_error_to_bytes(&e).as_slice(),), Some(&kwargs))
                    .expect("initializing an error.Abort failed"),
            )
        }
    }
}

/// Wrap a call to `func` so that Python's `SIGINT` handler is first stored,
/// then restored after the call to `func` and finally raised if
/// `func` returns a [`HgError::InterruptReceived`].
///
/// We cannot use [`Python::check_signals`] because it only works from the main
/// thread of the main interpreter. To that end, long-running Rust functions
/// need to cooperate by listening to their own `SIGINT` signal and return
/// the appropriate error on catching that signal: this is especially helpful
/// in multithreaded operations.
pub fn with_sigint_wrapper<R>(
    py: Python,
    func: impl FnOnce() -> Result<R, HgError>,
) -> PyResult<Result<R, HgError>> {
    let threading_py_mod = py.import(intern!(py, "threading"))?;
    let current_py_thread =
        threading_py_mod.call_method0(intern!(py, "current_thread"))?;
    let main_py_thread =
        threading_py_mod.call_method0(intern!(py, "main_thread"))?;
    if !current_py_thread.is(&main_py_thread) {
        tracing::debug!(
            "not running in the main Python thread, signal handling skipped"
        );
        return Ok(func());
    }

    let signal_py_mod = py.import(intern!(py, "signal"))?;
    let sigint_py_const = signal_py_mod.getattr(intern!(py, "SIGINT"))?;
    let old_handler = signal_py_mod
        .call_method1(intern!(py, "getsignal"), (sigint_py_const.clone(),))?;
    let res = func();
    // Reset the old signal handler in Python because we may have changed it
    signal_py_mod.call_method1(
        intern!(py, "signal"),
        (sigint_py_const.clone(), old_handler),
    )?;
    if let Err(HgError::InterruptReceived) = res {
        // Trigger the signal in Python
        signal_py_mod
            .call_method1(intern!(py, "raise_signal"), (sigint_py_const,))?;
    }
    Ok(res)
}

/// Transform hg-core warnings to Python bytes
pub fn hg_warnings_to_py_warnings(
    py: Python<'_>,
    warnings: HgWarningContext,
    root_dir: &Path,
) -> Result<Py<PyList>, PyErr> {
    let py_warnings = PyList::empty(py);
    warnings.finish(|w| {
        let mut buf = vec![];
        write_warning(&w, &mut buf, root_dir)?;
        py_warnings.append(PyBytes::new(py, &buf))
    })?;
    Ok(py_warnings.unbind())
}

/// Call the warnings callback from Python with translated warnings
pub fn handle_warnings(
    py: Python<'_>,
    warning_context: HgWarningContext,
    working_directory: &Path,
    on_warnings: Py<PyAny>,
) -> PyResult<()> {
    let py_warnings =
        hg_warnings_to_py_warnings(py, warning_context, working_directory)?;
    on_warnings.call1(py, (py_warnings,))?;
    Ok(())
}
