use std::path::Path;

use super::path_to_uri;

#[test]
fn path_to_uri_formats_posix_spaces_and_windows_drive_paths() {
    let posix = path_to_uri(Path::new("/tmp/repo"), "src/my file.rs");
    assert_eq!(
        posix.as_str(),
        "file:///tmp/repo/src/my%20file.rs",
        "spaces percent-encoded on POSIX paths"
    );
    let win = path_to_uri(Path::new(r"C:\work\repo"), r"src\lib.rs");
    assert_eq!(
        win.as_str(),
        "file:///C:/work/repo/src/lib.rs",
        "Windows drive colon preserved with leading slash"
    );
    let verbatim = path_to_uri(Path::new(r"\\?\C:\work\repo"), r"src\lib.rs");
    assert_eq!(
        verbatim.as_str(),
        "file:///C:/work/repo/src/lib.rs",
        "canonicalized Windows verbatim prefix stripped"
    );
    let unc = path_to_uri(Path::new(r"\\?\UNC\server\share\repo"), r"src\lib.rs");
    assert_eq!(
        unc.as_str(),
        "file://server/share/repo/src/lib.rs",
        "canonicalized Windows UNC verbatim prefix normalized"
    );
}
