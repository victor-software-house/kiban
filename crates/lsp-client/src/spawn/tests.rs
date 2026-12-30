use std::{collections::BTreeMap, env, ffi::OsStr, io::Read as _, path::Path, time::Duration};

use rstest::rstest;

use super::{hardened_command, run_bounded_probe, run_bounded_stdout, spawn_stdio_hardened};

#[rstest]
#[case::bad_flag("-c", false)]
#[case::missing_script("/nonexistent-kiban-probe-script", false)]
fn bounded_probe_reports_command_exit(#[case] flag: &str, #[case] expected: bool) {
    assert_eq!(
        run_bounded_probe(Path::new("/bin/sh"), flag, Duration::from_millis(200)),
        expected
    );
}

#[rstest]
#[case::captures_trimmed_stdout("printf 'hello\\n'", 2_000, Some("hello"))]
#[case::returns_none_on_nonzero_exit("exit 2", 2_000, None)]
#[case::reaps_on_timeout("sleep 5", 40, None)]
#[case::drains_large_stdout_without_pipe_deadlock("yes ok | head -n 50000", 2_000, Some("ok"))]
fn bounded_stdout_handles_output_exit_and_timeout(
    #[case] script: &str,
    #[case] timeout_ms: u64,
    #[case] expected_prefix: Option<&str>,
) {
    let out = run_bounded_stdout(
        Path::new("/bin/sh"),
        &["-c", script],
        Duration::from_millis(timeout_ms),
    );
    match expected_prefix {
        Some(prefix) => assert!(out.as_deref().is_some_and(|s| s.starts_with(prefix))),
        None => assert_eq!(out, None),
    }
}

#[rstest]
#[case::ld_preload("LD_PRELOAD", "DYLD_INSERT_LIBRARIES")]
#[case::dyld_insert("DYLD_INSERT_LIBRARIES", "LD_PRELOAD")]
fn hardened_command_strips_loader_vars_unless_explicitly_set(
    #[case] configured: &str,
    #[case] omitted: &str,
) {
    let empty = BTreeMap::new();
    let stripped = hardened_command(Path::new("/bin/sh"), &empty);
    let stripped_envs: BTreeMap<_, _> = stripped.get_envs().collect();
    assert_eq!(stripped_envs.get(OsStr::new(configured)), Some(&None));
    assert_eq!(stripped_envs.get(OsStr::new(omitted)), Some(&None));

    let mut explicit = BTreeMap::new();
    explicit.insert(configured.to_owned(), "/custom/lib.so".to_owned());
    let kept = hardened_command(Path::new("/bin/sh"), &explicit);
    let kept_envs: BTreeMap<_, _> = kept.get_envs().collect();
    assert_eq!(
        kept_envs.get(OsStr::new(configured)),
        Some(&Some(OsStr::new("/custom/lib.so")))
    );
    assert_eq!(kept_envs.get(OsStr::new(omitted)), Some(&None));
}

#[test]
fn spawn_stdio_hardened_runs_in_cwd_with_extra_env() {
    let mut env_map = BTreeMap::new();
    env_map.insert("KIBAN_SPAWN_TEST".to_owned(), "ok".to_owned());
    let mut child = spawn_stdio_hardened(
        Path::new("/bin/sh"),
        &[
            "-c".to_owned(),
            r#"printf '%s' "$KIBAN_SPAWN_TEST""#.to_owned(),
        ],
        &env::temp_dir(),
        &env_map,
    )
    .expect("spawn stdio");
    let mut out = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut out)
        .expect("read stdout");
    let status = child.wait().expect("wait child");
    assert!(status.success());
    assert_eq!(out, "ok");
}
