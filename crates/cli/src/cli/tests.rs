use std::fs;
#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use clap::CommandFactory as _;
use ctl_core::fixture::Suite;
use ctl_core::parser;

use super::{
    Cli, GitPresence, WalkBoundaries, WalkPosition, build_app, discover_repo_root, private_io,
};

#[test]
fn cli_debug_assert_and_catalog() {
    parser::verify::<Cli>();
    let _ = Cli::command();
    let catalog = build_app().catalog();
    assert_eq!(catalog.name, "kiban", "catalog carries binary name");
    assert!(catalog.command(&["check"]).is_some(), "check in catalog");
    assert!(catalog.command(&["plan"]).is_some(), "plan in catalog");
}

#[test]
fn discover_repo_root_falls_back_to_git_root_or_cwd() {
    let suite = Suite::new("cli-discover-git");
    let repo = suite.scenario("repo");
    repo.file(".git/HEAD", "ref: refs/heads/main\n");
    let nested = repo
        .file("crates/sub/lib.rs", "")
        .parent()
        .map(Path::to_path_buf);
    let expected = fs::canonicalize(repo.path()).expect("canonicalize repo");
    assert_eq!(discover_repo_root(&nested.expect("nested dir")), expected);

    let missing = repo.path().join("does-not-exist");
    assert_eq!(discover_repo_root(&missing), missing);
}

#[test]
fn walk_boundaries_enforce_stop_conditions() {
    let suite = Suite::new("cli-walk-boundaries");
    let root = suite.scenario("root");
    root.file("home/.git/HEAD", "ref: refs/heads/main\n");
    root.file("temp/keep", "");
    root.file("child/keep", "");
    let canon_home = fs::canonicalize(root.join("home")).expect("canonical home");
    let canon_temp = fs::canonicalize(root.join("temp")).expect("canonical temp");
    let canon_child = fs::canonicalize(root.join("child")).expect("canonical child");
    let marker = canon_home.join(".git");

    #[cfg(unix)]
    let process_uid = private_io::current_uid();
    let bounds = WalkBoundaries {
        home: Some(canon_home.clone()),
        temp: Some(canon_temp.clone()),
        #[cfg(unix)]
        process_uid,
    };

    assert!(bounds.should_probe(
        &canon_child,
        &marker,
        WalkPosition::Start,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        Path::new("/"),
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        &canon_temp,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        &canon_home,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(bounds.should_probe(
        &canon_home,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Present
    ));

    #[cfg(unix)]
    {
        fs::set_permissions(&canon_child, Permissions::from_mode(0o777)).expect("chmod 0777");
        assert!(!bounds.should_probe(
            &canon_child,
            &marker,
            WalkPosition::Ancestor,
            GitPresence::Absent
        ));
    }
}
