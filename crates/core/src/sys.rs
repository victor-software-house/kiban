//! Host OS, path normalization, private I/O, and safe Git launch helpers.

#[cfg(all(unix, feature = "mcp-daemon"))]
#[cfg_attr(docsrs, doc(cfg(all(unix, feature = "mcp-daemon"))))]
pub mod daemon_os;
pub mod fs_path;
pub mod git;
pub mod private_io;
