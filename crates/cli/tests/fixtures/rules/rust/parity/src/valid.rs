#[derive(Serialize)]
#[serde(tag = "status")]
pub enum Envelope {
    Ok {
        #[serde(flatten)]
        body: String,
    },
}

#[derive(Deserialize)]
pub enum Source {
    Git { url: String },
    Local { path: String },
}

#[derive(Deserialize)]
#[serde(tag = "ignored_on_struct")]
pub struct Plain {
    pub name: String,
}

#[cfg(test)]
mod tests {
    const FIXTURE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/en.tsv"));

    fn snap(out: &str) {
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
        "#);
    }
}

#[cfg(all(not(miri), test))]
fn load_non_miri() -> &'static str {
    include_str!("fixtures/en.tsv")
}

#[doc = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))]
#[cfg(doctest)]
struct ReadmeDoctestsDocFirst;
