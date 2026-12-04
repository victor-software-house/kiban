pub fn long_snap(out: &str) {
    insta::assert_snapshot!(out, @r#"
    1
    2
    3
    4
    5
    6
    7
    8
    9
    10
    11
    "#);
}

#[derive(Deserialize)]
#[serde(tag = "type")]
pub enum TaggedEnum {
    Git { url: String },
}

#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
pub enum UntaggedEnum {
    One(String),
}

#[derive(Deserialize)]
pub enum MixedEnum {
    #[serde(untagged)]
    Raw(String),
}

#[derive(Deserialize)]
pub struct Flattened {
    #[serde(flatten)]
    pub inner: String,
}

const RAW: &str = include_str!("rawr.lua");

#[cfg(not(test))]
const NOT_TEST_EMBED: &str = include_str!("rawr.lua");

#[cfg(feature = "test-utils")]
const FEATURE_EMBED: &str = include_str!("rawr.lua");

const CLIMB: &str = include_str!("../data/en.tsv");
const SPLIT_DOT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/.", "./shared/en.tsv"));
const MANIFEST_PROD: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/x.txt"));
const COMPUTED: &str = include_str!(env!("X"));
const ABSOLUTE: &str = include_str!("/abs/path.tsv");
