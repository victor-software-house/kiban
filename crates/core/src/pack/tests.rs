mod fixture;

use std::ffi::OsStr;

use self::fixture::TestDir;
use super::{
    BuiltinPackSource, CompositePackSource, DirectoryPackSource, PackSource, PmEnv,
    default_pack_roots, pack_roots_for_repo, pm_state_kiban_root,
};

#[test]
fn directory_and_composite_pack_sources_discover_and_prioritize_packs() {
    let base = TestDir::new("pack-scan");
    let root = base.mkdir("packs");

    let _ = base.write("packs/custom/init.luau", "return {}");
    let _ = base.write("packs/custom/types.d.luau", "-- types");
    let _ = base.write("packs/@acme/rust/init.luau", "return {}");
    let _ = base.write("packs/.hidden/init.luau", "return {}");
    let _ = base.write("packs/std/rust-workspace/init.luau", "return {}");
    let _ = base.mkdir("packs/@");
    let _ = base.write("packs/stray.txt", "ignore");

    let dir_source = DirectoryPackSource::scan(&[root, base.path().join("missing")]);
    assert!(dir_source.has_pack("@custom"), "flat pack found");
    assert!(dir_source.has_pack("custom"), "lookup without @ works");
    assert!(dir_source.has_pack("@acme/rust"), "scoped pack found");
    assert!(!dir_source.has_pack("@.hidden"), "hidden dir skipped");
    assert!(
        !dir_source.has_pack("@std/rust-workspace"),
        "builtin pack collision skipped"
    );
    assert_eq!(
        dir_source.luau_defs("@custom").as_deref(),
        Some("-- types"),
        "reads types.d.luau"
    );
    assert!(
        dir_source.luau_defs("@acme/rust").is_none(),
        "pack without types.d.luau returns None"
    );

    let composite = CompositePackSource::new(dir_source);
    assert!(
        composite.has_pack("@std/rust-workspace"),
        "builtin pack visible through composite"
    );
    assert!(
        composite.external_pack("@std/rust-workspace").is_none(),
        "builtin pack never resolves as external"
    );
    assert!(
        composite.luau_defs("@std/rust-workspace").is_none(),
        "builtin pack luau_defs delegates to builtin"
    );
    assert_eq!(
        composite.luau_defs("@custom").as_deref(),
        Some("-- types"),
        "external luau_defs visible through composite"
    );
    assert!(
        composite.external_pack("@custom").is_some(),
        "external_pack returns metadata"
    );
    assert_eq!(
        composite.external_packs().count(),
        2,
        "two external packs discovered"
    );

    let builtin = BuiltinPackSource;
    assert!(
        builtin.external_pack("@std/rust-workspace").is_none(),
        "builtin default external_pack is None"
    );
}

#[test]
fn pm_state_kiban_root_resolves_env_fallbacks_and_conflicts() {
    let base = TestDir::new("pack-pm-env");
    let repo = base.mkdir("repo");
    let _ = base.mkdir("repo/.config");

    assert!(
        pm_state_kiban_root(&repo, PmEnv::default()).is_none(),
        "no manifest yields None"
    );

    let _ = base.write("repo/pm.toml", "");
    assert!(
        pm_state_kiban_root(&repo, PmEnv::default()).is_none(),
        "missing state env yields None"
    );

    let state_dir = base.path().join("pm-state");
    let xdg_dir = base.path().join("xdg");
    let home_dir = base.path().join("home");

    let via_pm = pm_state_kiban_root(
        &repo,
        PmEnv {
            pm_state_dir: Some(state_dir.as_os_str()),
            xdg_state_home: None,
            home: None,
        },
    )
    .expect("pm_state_dir resolves");
    assert!(
        via_pm.starts_with(&state_dir),
        "pm_state_dir prefix: {}",
        via_pm.display()
    );

    let via_xdg = pm_state_kiban_root(
        &repo,
        PmEnv {
            pm_state_dir: Some(OsStr::new("")),
            xdg_state_home: Some(xdg_dir.as_os_str()),
            home: None,
        },
    )
    .expect("xdg fallback resolves");
    assert!(
        via_xdg.starts_with(xdg_dir.join("pm")),
        "xdg prefix: {}",
        via_xdg.display()
    );

    let via_home = pm_state_kiban_root(
        &repo,
        PmEnv {
            pm_state_dir: None,
            xdg_state_home: None,
            home: Some(home_dir.as_os_str()),
        },
    )
    .expect("home fallback resolves");
    assert!(
        via_home.starts_with(home_dir.join(".local").join("state").join("pm")),
        "home prefix: {}",
        via_home.display()
    );

    let _ = base.write("repo/.config/pm.toml", "");
    assert!(
        pm_state_kiban_root(
            &repo,
            PmEnv {
                pm_state_dir: Some(state_dir.as_os_str()),
                xdg_state_home: None,
                home: None,
            }
        )
        .is_none(),
        "conflicting manifests fail closed"
    );

    base.remove_file("repo/pm.toml");
    assert!(
        pm_state_kiban_root(
            &repo,
            PmEnv {
                pm_state_dir: Some(state_dir.as_os_str()),
                xdg_state_home: None,
                home: None,
            }
        )
        .is_some(),
        ".config/pm.toml alone resolves"
    );
}

#[test]
fn pack_roots_for_repo_orders_pm_env_and_share_dirs() {
    let base = TestDir::new("pack-roots");
    let repo = base.mkdir("repo");
    let _ = base.write("repo/pm.toml", "");
    let state_dir = base.path().join("pm-state");
    let pm_env = PmEnv {
        pm_state_dir: Some(state_dir.as_os_str()),
        xdg_state_home: None,
        home: None,
    };
    let via_pm = pm_state_kiban_root(&repo, pm_env).expect("pm root");
    TestDir::mkdir_abs(&via_pm);

    let bin_dir = base.mkdir("usr/bin");
    let share_dir = base.mkdir("usr/share/kiban");
    let extra_packs = base.path().join("extra-packs");
    let roots = pack_roots_for_repo(
        &repo,
        Some(extra_packs.as_os_str()),
        Some(bin_dir.as_os_str()),
        pm_env,
    );
    assert_eq!(
        roots.get(3..),
        Some([via_pm, extra_packs, share_dir].as_slice()),
        "discovers pm state, env, and sibling share roots in order"
    );

    let defaults = default_pack_roots(&repo, None, None);
    assert_eq!(defaults.len(), 3, "default_pack_roots returns 3 repo roots");
}
