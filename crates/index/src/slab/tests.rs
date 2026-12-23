use super::{SearchSlab, SlabConfig};

#[test]
fn six_layer_slab_matches_exact_camel_substring_container_and_fuzzy() {
    let cfg = SlabConfig::default();
    let slab = SearchSlab::build(
        ["parseConfigFile", "validate_user_token", "renderReport"],
        ["ConfigLoader", "AuthService"],
        cfg,
    );

    assert!(
        slab.may_match_exact("parseConfigFile", cfg),
        "exact symbol must match"
    );
    assert!(
        !slab.may_match_exact("nonExistentSymbolName", cfg),
        "unrelated symbol must be pruned"
    );
    assert!(
        slab.may_match_camel("PCF"),
        "CamelCase initials PCF must match parseConfigFile"
    );
    assert!(
        !slab.may_match_camel("XYZ"),
        "absent CamelCase initials must be pruned"
    );
    assert!(
        slab.may_match_substring("Config", cfg),
        "substring must match"
    );
    assert!(
        !slab.may_match_substring("zzyzx", cfg),
        "absent substring must be pruned"
    );
    assert!(
        slab.may_match_container("CL"),
        "container hump initials must match ConfigLoader"
    );
    assert!(
        slab.may_match_fuzzy("parseConf1gFile", 1),
        "single transposition typo must remain a candidate"
    );
    assert!(
        slab.may_match_fuzzy("parseKonfigFile", 1),
        "single substitution typo must remain a candidate"
    );
    assert!(
        !slab.may_match_fuzzy("zzzzzzzzzzzz", 1),
        "distant query must be pruned"
    );

    // Every substring of length 3 or more must match.
    let sym = "parseConfigFile";
    for start in 0..sym.len() {
        for end in (start + 3)..=sym.len() {
            let Some(sub) = sym.get(start..end) else {
                continue;
            };
            assert!(
                slab.may_match_substring(sub, cfg),
                "substring {sub:?} must never false-negative"
            );
        }
    }
}
