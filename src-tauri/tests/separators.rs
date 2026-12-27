use folio_csv::engine::{Document, Format, Sort};
use folio_csv::filter::Query;
use std::io::Write;
use std::sync::Arc;
use tempfile::NamedTempFile;

fn file(input: &[u8]) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(input).unwrap();
    f
}
fn explicit(separator: &str) -> Format {
    Format {
        separator: Some(separator.into()),
        ..Default::default()
    }
}
fn load(f: &NamedTempFile, fmt: Format) -> Arc<Document> {
    let d = Document::open(Some(f.path().to_owned()), fmt).unwrap();
    for _ in 0..2000 {
        let s = d.status();
        assert!(s.error.is_none(), "{:?}", s.error);
        if s.ready {
            return d;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("index timeout")
}

#[test]
fn detect_every_preset_and_preview_agrees_with_open() {
    for sep in [",", ";", "\t", "|", ":", "#", "~", " ", "||", "::"] {
        let f = file(format!("\u{FEFF}ID{sep}Nombre{sep}Nota\r\n1{sep}\"María{sep}Rosa\"{sep}\"A\"\"B\r\nC\"\r\n2{sep}Luis{sep}Bien").as_bytes());
        let preview = Document::preview(Some(f.path().into()), Format::default()).unwrap();
        assert_eq!(preview.format.separator.as_deref(), Some(sep), "{sep}");
        assert_eq!(preview.columns, ["ID", "Nombre", "Nota"]);
        assert_eq!(preview.rows[0][1], format!("María{sep}Rosa"));
        assert_eq!(preview.rows[0][2], "A\"B\r\nC");
        let d = load(&f, Format::default());
        assert_eq!(d.status().total, 2);
        for (i, row) in preview.rows.iter().enumerate() {
            assert_eq!(d.row_values(i as u64).unwrap(), *row);
        }
    }
}

#[test]
fn spaces_can_be_literal_or_collapsed_without_losing_empty_fields() {
    let f = file(b"  id   title    tag  \r\n  1  \"a b\"   \"\"  \r\n2    c d\n");
    let d = load(&f, Format::default());
    assert!(d.info().format.collapse_spaces);
    assert_eq!(d.status().width, 3);
    assert_eq!(d.row_values(0).unwrap(), ["1", "a b", ""]);
    assert_eq!(d.row_values(1).unwrap(), ["2", "c", "d"]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("spaces.txt");
    d.save(&out, false).unwrap();
    let reopened = Document::open(Some(out), d.info().format).unwrap();
    assert_eq!(reopened.row_values(0).unwrap(), ["1", "a b", ""]);
    let f = file(b"a b c\n1  3\n");
    let literal = load(&f, explicit(" "));
    assert_eq!(literal.row_values(0).unwrap(), ["1", "", "3"]);
    let exact = file(b"first  second\nx y  z\n");
    assert_eq!(
        load(&exact, explicit("  ")).row_values(0).unwrap(),
        ["x y", "z"]
    );
}

#[test]
fn arbitrary_literals_unicode_quotes_and_export_roundtrip() {
    for sep in ["||", "::", "<|>", "§", "✨", "aba", "%", " ; "] {
        let data = format!("id{sep}texto{sep}nota\n1{sep}\"uno{sep}dos\"{sep}\r2{sep}{sep}\"a \"\"b\"\"\nc\"\n3{sep}f{sep}g");
        let f = file(data.as_bytes());
        let d = load(&f, explicit(sep));
        assert_eq!(d.status().total, 3);
        assert_eq!(d.row_values(0).unwrap(), ["1", &format!("uno{sep}dos"), ""]);
        assert_eq!(d.row_values(1).unwrap(), ["2", "", "a \"b\"\nc"]);
        let edited = format!("nuevo{}", sep.chars().next().unwrap());
        d.edit(2, 1, edited.clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("export.dat");
        d.save(&out, false).unwrap();
        assert!(std::fs::read_to_string(&out).unwrap().contains(sep));
        let copy = Document::open(Some(out), explicit(sep)).unwrap();
        for id in 0..3 {
            assert_eq!(d.row_values(id).unwrap(), copy.row_values(id).unwrap());
        }
        assert_eq!(std::fs::read(f.path()).unwrap(), data.as_bytes());
    }
}

#[test]
fn windows1252_multibyte_separator_and_invalid_settings() {
    let f = file(b"id\xa7\xa7nombre\r\n1\xa7\xa7Pe\xf1a\n");
    for sep in ["", "\"", "##\n", "\0", "\r", "🧪"] {
        assert!(Document::preview(Some(f.path().into()), explicit(sep)).is_err());
        assert!(Document::open(Some(f.path().into()), explicit(sep)).is_err());
    }
    let d = load(&f, explicit("§§"));
    assert_eq!(d.info().format.encoding.as_deref(), Some("Windows-1252"));
    assert_eq!(d.row_values(0).unwrap(), ["1", "Peña"]);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("copy.txt");
    d.save(&out, false).unwrap();
    let reopened = Document::open(Some(out), explicit("§§")).unwrap();
    assert_eq!(reopened.row_values(0).unwrap(), ["1", "Peña"]);
}

#[test]
fn bounded_preview_keeps_the_last_partial_record_out() {
    let f = file(format!("a::b\n1::2\n3::\"{}\"\n", "á".repeat(90000)).as_bytes());
    let p = Document::preview(Some(f.path().into()), explicit("::")).unwrap();
    assert!(p.incomplete);
    assert_eq!(p.rows, [["1", "2"]]);
    let input = "x".repeat(190);
    let mut data = format!("hola@{input}\nuno@otro@mas\n");
    data.push_str(&"aa@bb\n".repeat(9));
    let f = file(data.as_bytes());
    let p = Document::preview(
        Some(f.path().into()),
        Format {
            no_header: true,
            ..explicit("@")
        },
    )
    .unwrap();
    assert_eq!(p.rows.len(), 6);
    assert!(p.uneven);
    assert_eq!(p.columns, ["Columna 1", "Columna 2", "Columna 3"]);
    assert!(p.rows[0][1].ends_with('…'));
    assert_eq!(
        load(
            &f,
            Format {
                no_header: true,
                ..explicit("@")
            }
        )
        .cell(0, 1)
        .unwrap(),
        input
    );
}

#[test]
fn sequence_index_paging_parallel_refine_sort_and_save_keep_source_offsets() {
    let mut input = "id<->lugar<->nota\r\n".to_string();
    for i in 0..145_000 {
        let city = if i % 5 == 0 { "Vigo" } else { "Madrid" };
        input.push_str(&format!(
            "{i}<->{city}<->\"este <-> campo\r\ntiene \"\"comillas\"\"\"\r\n"
        ));
    }
    let f = file(input.as_bytes());
    let d = load(&f, explicit("<->"));
    assert_eq!(d.status().total, 145_000);
    for id in [0, 63, 64, 255, 256, 33_111, 65_536, 99_999, 144_999] {
        assert_eq!(d.cell(id, 0).unwrap(), id.to_string());
        assert_eq!(
            d.cell(id, 2).unwrap(),
            "este <-> campo\r\ntiene \"comillas\""
        );
    }
    let base: Query =
        serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"}]}]}"#)
            .unwrap();
    assert_eq!(d.query(base, None).unwrap().count, 29000);
    let q: Query = serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"},{"column":0,"op":"gte","value":"144980"}]}]}"#).unwrap();
    let s = d
        .query(
            q,
            Some(Sort {
                column: 0,
                desc: true,
            }),
        )
        .unwrap();
    assert_eq!(s.count, 4);
    assert_eq!(s.execution.unwrap().mode, "incremental");
    assert_eq!(
        d.page(0, 4, 0, 1)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [144995, 144990, 144985, 144980]
    );
    d.edit(144995, 1, "Lugo".into()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("view.dat");
    assert_eq!(d.save(&out, true).unwrap(), 3);
    let copy = Document::open(Some(out), explicit("<->")).unwrap();
    assert_eq!(copy.cell(0, 0).unwrap(), "144990");
}

#[test]
fn projected_late_and_repeated_rules_handle_short_rows_and_maximum_byte_length() {
    let full = format!("{}#x#y\n", "v".repeat(250));
    assert_eq!(full.len(), 255);
    let data = format!("a#b#c\n{full}short\nsecond#x#\nthird#x#z\nlast#x#y");
    let f = file(data.as_bytes());
    let d = load(&f, explicit("#"));
    let q: Query = serde_json::from_str(r#"{"groups":[{"rules":[{"column":2,"op":"eq","value":"y"},{"column":1,"op":"eq","value":"x"},{"column":2,"op":"notEmpty"}]}]}"#).unwrap();
    assert_eq!(d.query(q, None).unwrap().count, 2);
    assert_eq!(
        d.page(0, 5, 0, 3)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [0, 4]
    );
    let q: Query =
        serde_json::from_str(r#"{"groups":[{"rules":[{"column":2,"op":"empty"}]}]}"#).unwrap();
    assert_eq!(d.query(q, None).unwrap().count, 2);
    assert_eq!(
        d.page(0, 5, 0, 3)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn sequence_across_read_buffer_and_multiline_empty_fields() {
    let prefix = "A".repeat(32 * 1024 - 1);
    let data = format!("{prefix}||\"1\n2\"||\nshort||||\"x\"\"y\"\r\n");
    let f = file(data.as_bytes());
    let fmt = Format {
        no_header: true,
        ..explicit("||")
    };
    let d = load(&f, fmt);
    assert_eq!(d.row_values(0).unwrap(), [prefix.as_str(), "1\n2", ""]);
    assert_eq!(d.row_values(1).unwrap(), ["short", "", "x\"y"]);
}

#[test]
fn auto_detect_distinguishes_literal_space_with_empty_field_from_collapsed_runs() {
    let literal = file(b"a b c\n1  3\n2 4 5\n");
    let d = load(&literal, Format::default());
    assert_eq!(d.info().format.separator.as_deref(), Some(" "));
    assert!(!d.info().format.collapse_spaces);
    assert_eq!(d.row_values(0).unwrap(), ["1", "", "3"]);

    let padded = file(b"  id   title    tag  \r\n  1  \"a b\"   \"\"  \r\n2    c d\n");
    let d = load(&padded, Format::default());
    assert_eq!(d.info().format.separator.as_deref(), Some(" "));
    assert!(d.info().format.collapse_spaces);
    assert_eq!(d.row_values(0).unwrap(), ["1", "a b", ""]);

    let double_gap = file(b"id  name\n1  Ana\n2  Luis\n");
    let d = load(&double_gap, Format::default());
    assert!(d.info().format.collapse_spaces);
    assert_eq!(d.status().width, 2);
    assert_eq!(d.row_values(0).unwrap(), ["1", "Ana"]);
}

#[test]
fn multibyte_projection_matches_full_parser_across_overlapping_quoted_and_long_chunks() {
    for sep in ["||", "<|>", "aba"] {
        let mut data = format!("id{sep}city{sep}tag{sep}note\r\n");
        let mut expected = Vec::new();
        for i in 0..20_000u64 {
            if i % 300 == 0 {
                data.push_str("\r\n");
            }
            if i == 100 {
                // Short/ragged row: missing city/tag/note.
                data.push_str(&format!("{i}\r\n"));
                continue;
            }
            if i == 101 {
                // Overlapping separator sequence for "aba" -> field 1 is "baVigo" (not "Vigo").
                data.push_str(&format!("{i}{sep}baVigo{sep}ok{sep}\r\n"));
                continue;
            }
            if i == 102 {
                // Consecutive empty fields and trailing separator.
                data.push_str(&format!("{i}{sep}{sep}{sep}\r\n"));
                continue;
            }
            let city = match i {
                8250 => "\"Vigo\"",
                8251 => &format!("\"Vigo{sep}Sur\""),
                8252 => "\"Vi\ngo\"",
                _ if i % 500 == 0 => "Vigo",
                _ => "Lugo",
            };
            let note = if i == 16_500 {
                "z".repeat(400)
            } else {
                format!("\"linea1{sep}\r\nlinea2\"")
            };
            if city == "Vigo" || i == 8250 {
                expected.push(i);
            }
            data.push_str(&format!("{i}{sep}{city}{sep}ok{sep}{note}\r\n"));
        }
        let f = file(data.as_bytes());
        let d = load(&f, explicit(sep));
        let query: Query =
            serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"}]}]}"#)
                .unwrap();
        // Unsorted query exercises multi-byte Projection::scan.
        let projected = d.query(query.clone(), None).unwrap();
        assert_eq!(projected.count, expected.len() as u64, "sep={sep}");
        let proj_ids: Vec<_> = d
            .page(0, 256, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(proj_ids, expected, "sep={sep}");
        // Fresh document with Sort forces full Sequence reader; must match exactly.
        let other = load(&f, explicit(sep));
        let full = other
            .query(
                query,
                Some(Sort {
                    column: 0,
                    desc: false,
                }),
            )
            .unwrap();
        assert_eq!(full.count, expected.len() as u64, "sep={sep}");
        let mut full_ids: Vec<_> = other
            .page(0, 256, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        full_ids.sort_unstable();
        assert_eq!(full_ids, expected, "sep={sep}");
        // Verify empty-field query on consecutive/short rows too.
        let empty_q: Query =
            serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"empty"}]}]}"#).unwrap();
        assert_eq!(d.query(empty_q, None).unwrap().count, 2, "sep={sep}");
    }
}

#[test]
fn parallel_sequence_indexer_handles_multiline_quotes_and_collapsed_spaces_across_blocks() {
    // > 4.5 MiB forces multiple 2 MiB parallel blocks in index_sequence_block.
    let mut input = "  id   city    note  \r\n".to_string();
    let total = 140_000u64;
    for i in 0..total {
        if i % 1000 == 0 {
            input.push_str("   \r\n");
        }
        let note = if i % 7 == 0 {
            "\"\""
        } else {
            "\"uno  dos\r\n\"\"tres\"\"\""
        };
        input.push_str(&format!("  {i}   Madrid   {note}  \r\n"));
    }
    assert!(input.len() > 4 * 1024 * 1024);
    let f = file(input.as_bytes());
    let fmt = Format {
        separator: Some(" ".into()),
        collapse_spaces: true,
        ..Default::default()
    };
    let d = load(&f, fmt);
    assert_eq!(d.status().total, total);
    assert_eq!(d.status().width, 3);
    for id in [0, 63, 64, 255, 256, 42_000, total - 1] {
        assert_eq!(d.cell(id, 0).unwrap(), id.to_string());
        assert_eq!(d.cell(id, 1).unwrap(), "Madrid");
        assert_eq!(
            d.cell(id, 2).unwrap(),
            if id % 7 == 0 {
                ""
            } else {
                "uno  dos\r\n\"tres\""
            }
        );
    }
}

fn encode_utf16(text: &str, big_endian: bool, bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if bom {
        out.extend_from_slice(if big_endian { b"\xfe\xff" } else { b"\xff\xfe" });
    }
    for unit in text.encode_utf16() {
        out.extend_from_slice(&if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        });
    }
    out
}

#[test]
fn utf16_le_be_with_and_without_bom_preview_open_filter_edit_and_export() {
    let text = "Pedido||Ciudad||Nota\r\n1||Córdoba||\"🚀 Café || frío\"\r\n2||Peña||Bien\r\n";
    for (big_endian, bom, expected_enc) in [
        (false, true, "UTF-16LE"),
        (true, true, "UTF-16BE"),
        (false, false, "UTF-16LE"),
    ] {
        let raw = encode_utf16(text, big_endian, bom);
        let f = file(&raw);
        let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
        assert_eq!(p.format.encoding.as_deref(), Some(expected_enc));
        assert_eq!(p.format.separator.as_deref(), Some("||"));
        assert_eq!(p.columns, ["Pedido", "Ciudad", "Nota"]);
        assert_eq!(p.rows[0][2], "🚀 Café || frío");

        let d = load(&f, Format::default());
        assert_eq!(d.info().format.encoding.as_deref(), Some(expected_enc));
        assert_eq!(d.info().size, raw.len() as u64);
        assert_eq!(d.row_values(0).unwrap(), ["1", "Córdoba", "🚀 Café || frío"]);
        assert_eq!(d.row_values(1).unwrap(), ["2", "Peña", "Bien"]);
        let q: Query =
            serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"córdoba"}]}]}"#)
                .unwrap();
        assert_eq!(d.query(q, None).unwrap().count, 1);
        d.edit(1, 1, "León".into()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("utf8.csv");
        d.save(&out, false).unwrap();
        let copy = Document::open(Some(out), Format::default()).unwrap();
        assert_eq!(copy.info().format.encoding.as_deref(), Some("UTF-8"));
        assert_eq!(copy.row_values(1).unwrap(), ["2", "León", "Bien"]);
    }

    // UTF-32 BOM and random binary with NULs must still be rejected.
    let utf32 = file(b"\xff\xfe\x00\x00a\x00\x00\x00");
    assert!(Document::preview(Some(utf32.path().into()), Format::default()).is_err());
    assert!(Document::open(Some(utf32.path().into()), Format::default()).is_err());
    let bin = file(b"\x00\x00\x01\x02\x00\x00\x03\x04");
    assert!(Document::open(Some(bin.path().into()), Format::default()).is_err());
}

#[test]
fn io4_windows_final_byte_is_not_a_sample_boundary() {
    let f = file(b"id,nombre\n1,Jos\xe9");
    let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(p.rows[0][1], "José");
    assert_eq!(
        load(&f, Format::default()).row_values(0).unwrap()[1],
        "José"
    );
}

#[test]
fn io4_utf16_preserves_literal_feff_after_bom() {
    for be in [true, false] {
        for sep in [",", "||"] {
            let f = file(&encode_utf16(
                &format!("\u{feff}id{sep}v\n1{sep}2\n"),
                be,
                true,
            ));
            let p = Document::preview(Some(f.path().into()), explicit(sep)).unwrap();
            assert_eq!(p.columns[0], "\u{feff}id");
            assert_eq!(load(&f, explicit(sep)).info().columns[0].name, p.columns[0]);
        }
    }
}
