use std::num::NonZeroUsize;

use super::{ThresholdPair, ThresholdSpec};

fn spec(warn: Option<usize>, fail: Option<usize>) -> ThresholdSpec<'static> {
    ThresholdSpec {
        rule: "rust/structure",
        warn_key: "warn_lines",
        fail_key: "max_lines",
        warn,
        fail,
        default_warn: 500,
        default_fail: 800,
        upper_bound: None,
    }
}

#[test]
fn resolves_defaults_when_both_omitted() {
    let pair = ThresholdPair::resolve(spec(None, None)).expect("default pair");
    assert_eq!(pair.warn.map(NonZeroUsize::get), Some(500));
    assert_eq!(pair.fail.map(NonZeroUsize::get), Some(800));
}

#[test]
fn clamps_default_warn_when_only_fail_is_lowered() {
    let pair = ThresholdPair::resolve(spec(None, Some(400))).expect("clamped pair");
    assert_eq!(pair.warn.map(NonZeroUsize::get), Some(400));
    assert_eq!(pair.fail.map(NonZeroUsize::get), Some(400));
}

#[test]
fn keeps_default_warn_when_fail_is_disabled_with_zero() {
    let pair = ThresholdPair::resolve(spec(None, Some(0))).expect("warn-only pair");
    assert_eq!(pair.warn.map(NonZeroUsize::get), Some(500));
    assert_eq!(pair.fail, None);
    assert!(pair.is_enabled());
}

#[test]
fn disables_both_limits_when_both_are_zero() {
    let pair = ThresholdPair::resolve(spec(Some(0), Some(0))).expect("disabled pair");
    assert_eq!(pair.warn, None);
    assert_eq!(pair.fail, None);
    assert!(!pair.is_enabled());
}

#[test]
fn rejects_explicit_inverted_limits() {
    let err = ThresholdPair::resolve(spec(Some(600), Some(400))).unwrap_err();
    assert_eq!(
        err.to_string(),
        "rust/structure.max_lines `400` out of range: must be at least warn_lines (600)"
    );
}

#[test]
fn rejects_explicit_warn_above_default_fail() {
    let err = ThresholdPair::resolve(spec(Some(900), None)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "rust/structure.max_lines `800` out of range: must be at least warn_lines (900)"
    );
}

#[test]
fn rejects_values_above_upper_bound() {
    let mut bounded = spec(Some(105), None);
    bounded.upper_bound = Some(100);
    let err = ThresholdPair::resolve(bounded).unwrap_err();
    assert_eq!(
        err.to_string(),
        "rust/structure.warn_lines `105` out of range: must be at most 100"
    );
}
