pub const EN: &str = include_str!("assets/en.tsv");
pub const DOTTED: &str = include_str!("assets/a..b.txt");
include!(concat!(env!("OUT_DIR"), "/gen.rs"));
