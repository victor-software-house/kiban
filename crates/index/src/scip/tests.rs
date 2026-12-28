mod fixture;

use std::io::Cursor;

use kiban_core::error::KibanError;
use rstest::rstest;

use self::fixture::TestDir;
use super::{
    RelationshipFlags, ScipRange, extract_short_symbol_name, read_scip_file, read_scip_reader,
    symbol_role,
};

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn push_tag(out: &mut Vec<u8>, field: u32, wire: u32) {
    push_varint(out, u64::from((field << 3) | wire));
}

fn push_bytes(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    push_tag(out, field, 2);
    push_varint(out, u64::try_from(payload.len()).unwrap_or(0));
    out.extend_from_slice(payload);
}

#[derive(Clone, Copy)]
enum UnknownTagsMode {
    Clean,
    IncludeUnknown,
}

fn build_sample_scip_bytes(mode: UnknownTagsMode) -> Vec<u8> {
    let include_unknown = matches!(mode, UnknownTagsMode::IncludeUnknown);
    let mut rel = Vec::new();
    push_bytes(&mut rel, 1, b"rust-analyzer cargo app 0.1.0 api/Service#");
    push_tag(&mut rel, 3, 0);
    push_varint(&mut rel, 1); // is_implementation = true
    push_tag(&mut rel, 4, 0);
    push_varint(&mut rel, 1); // is_type_definition = true

    let mut sym_info = Vec::new();
    push_bytes(
        &mut sym_info,
        1,
        b"rust-analyzer cargo app 0.1.0 impl/HttpService#",
    );
    push_bytes(&mut sym_info, 4, &rel);
    push_bytes(&mut sym_info, 6, b"HttpService");
    if include_unknown {
        push_tag(&mut sym_info, 99, 5);
        sym_info.extend_from_slice(&42u32.to_le_bytes());
    }

    let mut packed_range = Vec::new();
    push_varint(&mut packed_range, 4); // line 4 (0-indexed -> 1-indexed 5)
    push_varint(&mut packed_range, 2);
    push_varint(&mut packed_range, 13);

    let mut def_occ = Vec::new();
    push_bytes(&mut def_occ, 1, &packed_range);
    push_bytes(
        &mut def_occ,
        2,
        b"rust-analyzer cargo app 0.1.0 impl/HttpService#",
    );
    push_tag(&mut def_occ, 3, 0);
    push_varint(&mut def_occ, u64::from(symbol_role::DEFINITION));

    let mut ref_occ = Vec::new();
    // Unpacked 4-element range
    for val in [9u64, 4, 10, 12] {
        push_tag(&mut ref_occ, 1, 0);
        push_varint(&mut ref_occ, val);
    }
    push_bytes(
        &mut ref_occ,
        2,
        b"rust-analyzer cargo app 0.1.0 api/Service#",
    );
    push_tag(&mut ref_occ, 3, 0);
    push_varint(&mut ref_occ, u64::from(symbol_role::READ_ACCESS));

    let mut doc = Vec::new();
    push_bytes(&mut doc, 1, b"src/http.rs");
    push_bytes(&mut doc, 4, b"rust");
    push_bytes(&mut doc, 5, b"pub struct HttpService;\n");
    push_bytes(&mut doc, 2, &def_occ);
    push_bytes(&mut doc, 2, &ref_occ);
    push_bytes(&mut doc, 3, &sym_info);
    if include_unknown {
        push_tag(&mut doc, 77, 1);
        doc.extend_from_slice(&999u64.to_le_bytes());
        push_bytes(&mut doc, 88, b"future-optional-extension");
    }

    let mut index = Vec::new();
    if include_unknown {
        push_tag(&mut index, 42, 0);
        push_varint(&mut index, 123_456);
    }
    push_bytes(&mut index, 2, &doc);
    index
}

#[rstest]
#[case::clean(UnknownTagsMode::Clean)]
#[case::with_unknown_tags(UnknownTagsMode::IncludeUnknown)]
fn decodes_scip_document_occurrences_and_relationships(#[case] mode: UnknownTagsMode) {
    let bytes = build_sample_scip_bytes(mode);
    let mut docs = Vec::new();
    let stats = read_scip_reader(
        Cursor::new(&bytes),
        1024 * 1024,
        "fixture.scip",
        |doc| {
            docs.push(doc);
            Ok(())
        },
        |_| {},
    )
    .expect("decode scip");

    assert_eq!(stats.documents, 1, "one document streamed");
    assert_eq!(docs.len(), 1, "one document collected");
    let doc = &docs[0];
    assert_eq!(doc.relative_path, "src/http.rs", "relative_path");
    assert_eq!(doc.language.as_deref(), Some("rust"), "language");
    assert_eq!(
        doc.text_blake3,
        Some(*blake3::hash(b"pub struct HttpService;\n").as_bytes()),
        "embedded text hashed with blake3"
    );
    assert_eq!(doc.occurrences.len(), 2, "two occurrences");
    assert!(doc.occurrences[0].is_definition(), "first is definition");
    assert_eq!(
        doc.occurrences[0].range,
        ScipRange {
            start_line: 4,
            start_col: 2,
            end_line: 4,
            end_col: 13,
        },
        "packed 3-element range decoded"
    );
    assert!(doc.occurrences[1].is_reference(), "second is reference");
    assert_eq!(
        doc.occurrences[1].range,
        ScipRange {
            start_line: 9,
            start_col: 4,
            end_line: 10,
            end_col: 12,
        },
        "unpacked 4-element range decoded"
    );

    assert_eq!(doc.symbols.len(), 1, "one symbol info");
    assert_eq!(
        doc.symbols[0].display_name.as_deref(),
        Some("HttpService"),
        "display_name"
    );
    assert_eq!(doc.symbols[0].relationships.len(), 1, "one relationship");
    let rel = &doc.symbols[0].relationships[0];
    assert_eq!(
        rel.flags,
        RelationshipFlags::from_bits(
            RelationshipFlags::IMPLEMENTATION | RelationshipFlags::TYPE_DEFINITION
        ),
        "relationship flags"
    );
    assert!(rel.flags.is_implementation(), "is_implementation");
    assert!(rel.flags.is_type_definition(), "is_type_definition");
}

#[test]
fn enforces_max_artifact_bytes_cap_on_file_and_stream() {
    let dir = TestDir::new();
    let bytes = build_sample_scip_bytes(UnknownTagsMode::Clean);
    let path = dir.write_bytes("index.scip", &bytes);

    let err = read_scip_file(&path, 16).expect_err("oversized file must fail");
    assert!(
        matches!(
            err,
            KibanError::OutOfRange {
                name: _,
                actual: _,
                constraint: _,
            }
        ),
        "expected OutOfRange, got {err:?}"
    );

    let stream_err = read_scip_reader(Cursor::new(&bytes), 16, "stream.scip", |_| Ok(()), |_| {})
        .expect_err("oversized stream must fail");
    assert!(
        matches!(
            stream_err,
            KibanError::OutOfRange {
                name: _,
                actual: _,
                constraint: _,
            }
        ),
        "expected OutOfRange on stream, got {stream_err:?}"
    );
}

#[rstest]
#[case::rust_fn("rust-analyzer cargo app 0.1.0 mod/Client#connect().", "connect")]
#[case::rust_type("rust-analyzer cargo app 0.1.0 api/Service#", "Service")]
#[case::backticked(
    "scip-typescript npm app 1.0.0 `src/api`/handleRequest().",
    "handleRequest"
)]
#[case::plain("helper_fn", "helper_fn")]
fn extracts_short_symbol_name(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(extract_short_symbol_name(raw), expected, "short name");
}
