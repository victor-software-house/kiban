//! OS dynamic library loader for Tree-sitter grammars.
//!
//! Uses `dlopen`/`dlsym`/`dlclose` on Unix and `LoadLibraryW`/`GetProcAddress`/
//! `FreeLibrary` on Windows with zero extra crates. Bad symbols or ABI errors
//! unload the library right away. Valid handles stay loaded until process exit
//! so [`tree_sitter::Language`] pointers stay valid across threads.

use std::{
    ffi::c_void,
    mem,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use thiserror::Error;
use tree_sitter::{
    LANGUAGE_VERSION, Language as TsLanguage, MIN_COMPATIBLE_LANGUAGE_VERSION,
    ffi::{TSLanguage, ts_language_abi_version},
};

type LanguageEntryFn = unsafe extern "C" fn() -> *const TSLanguage;

/// Monotonic counter of native OS library open attempts (`dlopen` /
/// `LoadLibraryW`) made by this process.
static NATIVE_OPEN_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

/// Returns how many times the OS shared library loader was invoked in this
/// process.
#[must_use]
pub(crate) fn native_open_attempts() -> usize {
    NATIVE_OPEN_ATTEMPTS.load(Ordering::Acquire)
}

/// Failure returned when opening or validating a dynamic Tree-sitter library.
#[derive(Debug, Error)]
pub(crate) enum LibraryLoadError {
    /// The shared library could not be opened by the OS loader.
    #[error("failed to open dynamic library `{}`: {detail}", path.display())]
    OpenFailed {
        /// Path passed to the OS loader.
        path: PathBuf,
        /// OS loader error string.
        detail: String,
    },
    /// The configured entry symbol was not exported by the shared library.
    #[error("symbol `{symbol}` not found in `{}`: {detail}", path.display())]
    MissingSymbol {
        /// Path to the opened library.
        path: PathBuf,
        /// Expected C symbol name.
        symbol: String,
        /// OS loader error string.
        detail: String,
    },
    /// The exported C entry function returned a null `TSLanguage` pointer.
    #[error("symbol `{symbol}` in `{}` returned a null TSLanguage pointer", path.display())]
    NullLanguage {
        /// Path to the opened library.
        path: PathBuf,
        /// Invoked C symbol name.
        symbol: String,
    },
    /// The exported `TSLanguage` ABI version lies outside Tree-sitter's
    /// supported compatibility range.
    #[error(
        "unsupported Tree-sitter ABI version {actual} in `{}` (expected {min}..={max})",
        path.display()
    )]
    AbiMismatch {
        /// Path to the opened library.
        path: PathBuf,
        /// ABI version reported by the library.
        actual: usize,
        /// Minimum compatible ABI version.
        min: usize,
        /// Maximum supported ABI version.
        max: usize,
    },
}

/// Validated dynamic Tree-sitter grammar returned by [`load_ts_language`].
#[derive(Debug, Clone)]
pub(crate) struct ValidatedLanguage {
    /// Safe owned Tree-sitter language handle backed by a process-retained
    /// shared library.
    pub(crate) language: TsLanguage,
    /// Verified Tree-sitter ABI version number.
    pub(crate) abi_version: usize,
}

/// Opens `path`, resolves `symbol`, verifies its non-null `TSLanguage*` and
/// ABI version, and retains the OS library handle until process exit on
/// success.
///
/// Any failure drops the OS handle immediately before returning.
#[expect(
    unsafe_code,
    reason = "invokes the validated C Tree-sitter entry symbol and wraps its non-null pointer"
)]
pub(crate) fn load_ts_language(
    path: &Path,
    symbol: &str,
) -> Result<ValidatedLanguage, LibraryLoadError> {
    let lib = RawLibrary::open(path)?;
    let raw_sym = lib.symbol(path, symbol)?;

    // Safety: `raw_sym` is a non-null symbol from `dlsym` or `GetProcAddress`
    // for the C entry function `const TSLanguage *symbol(void)`.
    let entry: LanguageEntryFn = unsafe { mem::transmute::<*mut c_void, LanguageEntryFn>(raw_sym) };

    // Safety: Calling the exported zero-arg C function returns a pointer to
    // its static `TSLanguage` table.
    let lang_ptr = unsafe { entry() };
    if lang_ptr.is_null() {
        return Err(LibraryLoadError::NullLanguage {
            path: path.to_path_buf(),
            symbol: symbol.to_owned(),
        });
    }

    // Safety: `lang_ptr` is non-null and points to a `TSLanguage` struct with
    // a stable leading `uint32_t abi_version` field.
    let raw_abi = unsafe { ts_language_abi_version(lang_ptr) };
    let abi_version = usize::try_from(raw_abi).unwrap_or(usize::MAX);
    if !(MIN_COMPATIBLE_LANGUAGE_VERSION..=LANGUAGE_VERSION).contains(&abi_version) {
        return Err(LibraryLoadError::AbiMismatch {
            path: path.to_path_buf(),
            actual: abi_version,
            min: MIN_COMPATIBLE_LANGUAGE_VERSION,
            max: LANGUAGE_VERSION,
        });
    }

    retain_library(lib);

    // Safety: `lang_ptr` is non-null, its ABI is in range, and its backing
    // library stays in the process pool until exit.
    let language = unsafe { TsLanguage::from_raw(lang_ptr) };
    Ok(ValidatedLanguage {
        language,
        abi_version,
    })
}

fn retain_library(lib: RawLibrary) {
    static RETAINED: OnceLock<Mutex<Vec<RawLibrary>>> = OnceLock::new();
    let pool = RETAINED.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = pool.lock().unwrap_or_else(PoisonError::into_inner);
    guard.push(lib);
}

#[derive(Debug)]
struct RawLibrary {
    handle: *mut c_void,
}

#[expect(
    unsafe_code,
    reason = "OS dynamic library handles are opaque process-global pointers safe to send to the retention pool"
)]
// Safety: `RawLibrary` stores an OS module handle (`dlopen` / `LoadLibraryW`)
// kept in a mutex-guarded process pool.
unsafe impl Send for RawLibrary {}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "direct POSIX dlopen/dlsym/dlclose bindings keep binary growth under 5 KB"
)]
mod platform {
    use std::{
        ffi::{CStr, CString, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt as _,
        path::Path,
        ptr,
        sync::atomic::Ordering,
    };

    use super::{LibraryLoadError, NATIVE_OPEN_ATTEMPTS, RawLibrary};

    const RTLD_NOW: c_int = 0x2;
    #[cfg(target_vendor = "apple")]
    const RTLD_LOCAL: c_int = 0x4;
    #[cfg(not(target_vendor = "apple"))]
    const RTLD_LOCAL: c_int = 0x0;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn dlerror() -> *const c_char;
    }

    impl RawLibrary {
        pub(super) fn open(path: &Path) -> Result<Self, LibraryLoadError> {
            let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_err| {
                LibraryLoadError::OpenFailed {
                    path: path.to_path_buf(),
                    detail: "path contains an interior NUL byte".to_owned(),
                }
            })?;
            NATIVE_OPEN_ATTEMPTS.fetch_add(1, Ordering::AcqRel);
            // Safety: `c_path` is a valid null-terminated path string and
            // `RTLD_NOW | RTLD_LOCAL` is a valid POSIX `dlopen` mode.
            let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
            if handle.is_null() {
                return Err(LibraryLoadError::OpenFailed {
                    path: path.to_path_buf(),
                    detail: last_dlerror(),
                });
            }
            Ok(Self { handle })
        }

        pub(super) fn symbol(
            &self,
            path: &Path,
            name: &str,
        ) -> Result<*mut c_void, LibraryLoadError> {
            let c_sym = CString::new(name).map_err(|_err| LibraryLoadError::MissingSymbol {
                path: path.to_path_buf(),
                symbol: name.to_owned(),
                detail: "symbol contains an interior NUL byte".to_owned(),
            })?;
            // Safety: `self.handle` is a live `dlopen` handle and `c_sym` is
            // null-terminated.
            let sym = unsafe { dlsym(self.handle, c_sym.as_ptr()) };
            if sym.is_null() {
                return Err(LibraryLoadError::MissingSymbol {
                    path: path.to_path_buf(),
                    symbol: name.to_owned(),
                    detail: last_dlerror(),
                });
            }
            Ok(sym)
        }
    }

    impl Drop for RawLibrary {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // Safety: `self.handle` came from `dlopen` and is still open.
                let _ = unsafe { dlclose(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }

    fn last_dlerror() -> String {
        // Safety: `dlerror` returns either null or a null-terminated error
        // string owned by the dynamic linker.
        let ptr = unsafe { dlerror() };
        if ptr.is_null() {
            return "unknown dynamic linker error".to_owned();
        }
        // Safety: `ptr` is non-null and null-terminated per POSIX `dlerror`.
        let cstr = unsafe { CStr::from_ptr(ptr) };
        cstr.to_string_lossy().into_owned()
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "direct kernel32 LoadLibraryW/GetProcAddress/FreeLibrary bindings keep binary growth under 5 KB"
)]
mod platform {
    use std::{
        ffi::{CString, c_char, c_void},
        os::windows::ffi::OsStrExt as _,
        path::Path,
        ptr,
        sync::atomic::Ordering,
    };

    use super::{LibraryLoadError, NATIVE_OPEN_ATTEMPTS, RawLibrary};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    impl RawLibrary {
        pub(super) fn open(path: &Path) -> Result<Self, LibraryLoadError> {
            let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            if wide.contains(&0) {
                return Err(LibraryLoadError::OpenFailed {
                    path: path.to_path_buf(),
                    detail: "path contains an interior NUL character".to_owned(),
                });
            }
            wide.push(0);
            NATIVE_OPEN_ATTEMPTS.fetch_add(1, Ordering::AcqRel);
            // Safety: `wide` is a valid null-terminated UTF-16 path string.
            let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
            if handle.is_null() {
                return Err(LibraryLoadError::OpenFailed {
                    path: path.to_path_buf(),
                    detail: format!("Win32 error {}", last_win32_error()),
                });
            }
            Ok(Self { handle })
        }

        pub(super) fn symbol(
            &self,
            path: &Path,
            name: &str,
        ) -> Result<*mut c_void, LibraryLoadError> {
            let c_sym = CString::new(name).map_err(|_err| LibraryLoadError::MissingSymbol {
                path: path.to_path_buf(),
                symbol: name.to_owned(),
                detail: "symbol contains an interior NUL byte".to_owned(),
            })?;
            // Safety: `self.handle` is a live `HMODULE` and `c_sym` is
            // null-terminated.
            let sym = unsafe { GetProcAddress(self.handle, c_sym.as_ptr()) };
            if sym.is_null() {
                return Err(LibraryLoadError::MissingSymbol {
                    path: path.to_path_buf(),
                    symbol: name.to_owned(),
                    detail: format!("Win32 error {}", last_win32_error()),
                });
            }
            Ok(sym)
        }
    }

    impl Drop for RawLibrary {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // Safety: `self.handle` came from `LoadLibraryW` and is still
                // open.
                let _ = unsafe { FreeLibrary(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }

    fn last_win32_error() -> u32 {
        // Safety: `GetLastError` reads the calling thread's Win32 error code.
        unsafe { GetLastError() }
    }
}
