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

#[test]
fn detect_multiline_codex_reproducers_and_sizes() {
    use folio_csv::engine::DiffRequest;

    // A. Codex audit219 exact reproducers: notas0/1, precio0/1, multi0/1.
    let mut notas0 = String::from("ID;Notas;Precio\n");
    let mut notas1 = String::from("ID;Notas;Precio\n");
    for j in 1..=10 {
        let note = "Entrega pendiente\nCliente avisado\nRevisar mañana";
        notas0.push_str(&format!("{j};\"{note}\";{}\n", if j == 1 { 25 } else { 10 }));
        notas1.push_str(&format!("{j};\"{note}\";{}\n", if j == 1 { 26 } else { 10 }));
    }
    let fn0 = file(notas0.as_bytes());
    let fn1 = file(notas1.as_bytes());
    let pn = Document::preview(Some(fn0.path().into()), Format::default()).unwrap();
    assert_eq!(pn.format.separator.as_deref(), Some(";"));
    assert_eq!(pn.columns, ["ID", "Notas", "Precio"]);
    let dn0 = load(&fn0, Format::default());
    let dn1 = load(&fn1, Format::default());
    assert_eq!(dn0.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dn0.status().total, 10);
    assert_eq!(dn1.status().total, 10);
    assert_eq!(dn0.detect_diff_key(&dn1).unwrap(), Some(0));
    let req_id = DiffRequest {
        key_column: Some("ID".into()),
        case_sensitive: true,
    };
    let qn = dn0.diff(&dn1, req_id.clone()).unwrap();
    let on = dn0.diff_offline(&dn1, req_id.clone()).unwrap();
    assert_eq!((qn.added, qn.removed, qn.modified, qn.unchanged), (0, 0, 1, 9));
    assert_eq!(
        (on.summary.added, on.summary.removed, on.summary.modified, on.summary.unchanged),
        (0, 0, 1, 9)
    );
    assert_eq!(dn0.row_values(0).unwrap()[1], "Entrega pendiente\nCliente avisado\nRevisar mañana");

    let p0 = "ID;\"Precio\nsin IVA\";\"Precio\ncon IVA\";\"Total\ncon IVA\"\nP1;10;12;24\n";
    let p1 = "ID;\"Precio\nsin IVA\";\"Precio\ncon IVA\";\"Total\ncon IVA\"\nP1;10;12;25\n";
    let fp0 = file(p0.as_bytes());
    let fp1 = file(p1.as_bytes());
    let dp0 = load(&fp0, Format::default());
    let dp1 = load(&fp1, Format::default());
    assert_eq!(dp0.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dp0.status().total, 1);
    assert_eq!(dp1.status().total, 1);
    assert_eq!(dp0.detect_diff_key(&dp1).unwrap(), Some(0));
    let qp = dp0.diff(&dp1, req_id.clone()).unwrap();
    assert_eq!((qp.added, qp.removed, qp.modified, qp.unchanged), (0, 0, 1, 0));

    let m0 = "ID;\"A\nB\";\"A\nB → A\nB (columna 2)\";\"A\nB (columna 2) → A\nB (columna 2)\"\nP1;0;1;2\n";
    let m1 = "ID;\"A\nB\";\"A\nB\";\"A\nB → A\nB (columna 2)\";\"A\nB (columna 2) → A\nB (columna 2)\"\nP1;100;999;101;102\n";
    let fm0 = file(m0.as_bytes());
    let fm1 = file(m1.as_bytes());
    let dm0 = load(&fm0, Format::default());
    let dm1 = load(&fm1, Format::default());
    assert_eq!(dm0.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dm1.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dm0.status().total, 1);
    assert_eq!(dm1.status().total, 1);
    assert_eq!(dm0.detect_diff_key(&dm1).unwrap(), Some(0));
    let qm = dm0.diff(&dm1, req_id.clone()).unwrap();
    let om = dm0.diff_offline(&dm1, req_id).unwrap();
    assert_eq!((qm.added, qm.removed, qm.modified, qm.unchanged), (0, 0, 1, 0));
    assert_eq!(
        (om.summary.added, om.summary.removed, om.summary.modified, om.summary.unchanged),
        (0, 0, 1, 0)
    );
    let mcols: Vec<&str> = qm.samples[0].changes.iter().map(|c| c.column.as_str()).collect();
    let muniq: std::collections::HashSet<&str> = mcols.iter().copied().collect();
    assert_eq!(mcols.len(), 3);
    assert_eq!(muniq.len(), 3);

    // B. Sizes 1, 2, 10, 31, 32, 33, 100, 1000, 10000 with multiline quoted spaces.
    for n in [1usize, 2, 10, 31, 32, 33, 100, 1_000, 10_000] {
        let mut buf = String::from("ID;Notas;Precio\n");
        for i in 1..=n {
            buf.push_str(&format!("{i};\"linea uno con espacios\nlinea dos\nlinea tres\";10\n"));
        }
        let f = file(buf.as_bytes());
        let d = load(&f, Format::default());
        assert_eq!(d.info().format.separator.as_deref(), Some(";"), "n={n}");
        assert_eq!(d.status().total, n as u64, "n={n}");
        assert_eq!(d.status().width, 3, "n={n}");
    }
}

#[test]
fn detect_edge_cases_quotes_newlines_encodings_spaces_and_single_column() {
    // C, D, E, F, G: multiline headers, escaped quotes, embedded separators, LF/CRLF/CR.
    for eol in ["\n", "\r\n", "\r"] {
        for sep in [",", ";", "\t", "|"] {
            let text = format!(
                "\"ID{eol}num\"{sep}\"Nota{eol}detallada\"{sep}Importe{eol}1{sep}\"dice \"\"hola{sep}mundo\"\"{eol}y adiós\"{sep}\"12,50\"{eol}2{sep}\"a{sep}b{eol}c\"{sep}20{eol}"
            );
            let f = file(text.as_bytes());
            let d = load(&f, Format::default());
            assert_eq!(d.info().format.separator.as_deref(), Some(sep), "eol={eol:?} sep={sep:?}");
            assert_eq!(d.status().total, 2);
            assert_eq!(d.status().width, 3);
            assert!(d.row_values(0).unwrap()[1].contains(&format!("\"hola{sep}mundo\"")));
        }
    }

    // J, K: legitimate space-delimited file even when values carry commas/colons.
    let space_legit = file(b"id hora importe ciudad\n1 12:30 10,50 Madrid\n2 14:45 20,75 Vigo\n3 16:00 30,00 Lugo\n");
    let ds = load(&space_legit, Format::default());
    assert_eq!(ds.info().format.separator.as_deref(), Some(" "));
    assert_eq!(ds.status().total, 3);
    assert_eq!(ds.status().width, 4);
    assert_eq!(ds.row_values(0).unwrap(), ["1", "12:30", "10,50", "Madrid"]);

    // K: prose with many spaces inside semicolon/comma CSV.
    let prose = file(b"id;descripcion;estado\n1;\"Esto es un texto libre muy largo con muchos espacios entre palabras\";OK\n2;\"Otro texto extenso con varias palabras y comas, puntos y mas\";OK\n");
    let dp = load(&prose, Format::default());
    assert_eq!(dp.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dp.status().width, 3);

    // L: single-column files (including spaces inside names).
    let single = file("Ciudad\nSan Sebastián\nA Coruña\n".as_bytes());
    let d1 = load(&single, Format::default());
    assert_eq!(d1.status().width, 1);
    assert_eq!(d1.status().total, 2);
    assert_eq!(d1.row_values(0).unwrap(), ["San Sebastián"]);

    // M: headerless multiline CSV with spaces in every physical line.
    let mut no_hdr = String::new();
    for i in 1..=10 {
        no_hdr.push_str(&format!("{i};\"Entrega pendiente\nCliente avisado\nRevisar mañana\";10\n"));
    }
    let fnh = file(no_hdr.as_bytes());
    let dnh = load(
        &fnh,
        Format {
            no_header: true,
            ..Default::default()
        },
    );
    assert_eq!(dnh.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dnh.status().total, 10);
    assert_eq!(dnh.status().width, 3);

    // N: empty fields, trailing empty column, blank lines.
    let empties = file(b"\n\nID;Texto;Extra;\n1;\"uno\ndos\";;\n\n2;;;\"fin\"\n\n");
    let de = load(&empties, Format::default());
    assert_eq!(de.info().format.separator.as_deref(), Some(";"));
    assert_eq!(de.status().total, 2);
    assert_eq!(de.status().width, 4);
    assert_eq!(de.row_values(0).unwrap(), ["1", "uno\ndos", "", ""]);
    assert_eq!(de.row_values(1).unwrap(), ["2", "", "", "fin"]);

    // O: UTF-8 BOM, Windows-1252, UTF-16LE, Unicode.
    let bom = file("\u{FEFF}\"ID\";\"Notas\"\n1;\"Ma\u{00F1}ana\nCaf\u{00E9}\"\n".as_bytes());
    let dbom = load(&bom, Format::default());
    assert_eq!(dbom.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dbom.info().columns[0].name, "ID");
    assert_eq!(dbom.row_values(0).unwrap()[1], "Mañana\nCafé");

    let win1252 = file(b"ID;Notas;Ciudad\r\n1;\"Entrega ma\xf1ana\r\nCliente avisado\";C\xe1diz\r\n");
    let dw = load(&win1252, Format::default());
    assert_eq!(dw.info().format.encoding.as_deref(), Some("Windows-1252"));
    assert_eq!(dw.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dw.row_values(0).unwrap()[2], "Cádiz");

    let u16 = file(&encode_utf16("ID;Notas\r\n1;\"Hola\r\nMundo 🚀\"\r\n", false, true));
    let du16 = load(&u16, Format::default());
    assert_eq!(du16.info().format.encoding.as_deref(), Some("UTF-16LE"));
    assert_eq!(du16.info().format.separator.as_deref(), Some(";"));
    assert_eq!(du16.row_values(0).unwrap()[1], "Hola\r\nMundo 🚀");
}

#[test]
fn detect_handles_sample_truncation_inside_quotes_and_explicit_override() {
    // P, Q: sample truncated mid-quote right across 128 KiB SAMPLE_BYTES boundary.
    let mut big = String::from("ID;Notas;Precio\n");
    big.push_str("1;\"linea uno\nlinea dos\nlinea tres\";25\n");
    big.push_str(&format!("2;\"{} ", "texto con espacios".repeat(8000)));
    big.push_str("\ncontinuacion\nfinal\";30\n");
    assert!(big.len() > 128 * 1024);
    let f = file(big.as_bytes());
    let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(p.format.separator.as_deref(), Some(";"));
    assert!(p.incomplete);
    assert_eq!(p.rows.len(), 1);
    let d = load(&f, Format::default());
    assert_eq!(d.info().format.separator.as_deref(), Some(";"));
    assert_eq!(d.status().total, 2);
    assert_eq!(d.row_values(1).unwrap()[2], "30");

    // First record itself exceeds 128 KiB and is truncated inside quotes.
    let huge_first = format!("ID;Notas;Precio\n1;\"{}\nfin\";99\n", "palabra ".repeat(20_000));
    let fh = file(huge_first.as_bytes());
    let dh = load(&fh, Format::default());
    assert_eq!(dh.info().format.separator.as_deref(), Some(";"));
    assert_eq!(dh.status().total, 1);
    assert_eq!(dh.row_values(0).unwrap()[2], "99");

    // R: explicit separator always overrides auto-detection.
    let amb = file(b"a,b;c\n1,2;3\n4,5;6\n");
    assert_eq!(load(&amb, Format::default()).info().format.separator.as_deref(), Some(","));
    let forced = load(&amb, explicit(";"));
    assert_eq!(forced.info().format.separator.as_deref(), Some(";"));
    assert_eq!(forced.status().width, 2);
    assert_eq!(forced.row_values(0).unwrap(), ["1,2", "3"]);

    // S: compare heterogeneous delimiters (A=';', B=',') and (A='\t', B='||').
    use folio_csv::engine::DiffRequest;
    let fa = file("ID;Notas;Precio\n1;\"a b\nc d\";10\n2;\"x y\nz w\";20\n".as_bytes());
    let fb = file("ID,Notas,Precio\n1,\"a b\nc d\",11\n2,\"x y\nz w\",20\n".as_bytes());
    let da = load(&fa, Format::default());
    let db = load(&fb, Format::default());
    assert_eq!(da.info().format.separator.as_deref(), Some(";"));
    assert_eq!(db.info().format.separator.as_deref(), Some(","));
    let req = DiffRequest {
        key_column: Some("ID".into()),
        case_sensitive: true,
    };
    let fast = da.diff(&db, req.clone()).unwrap();
    let disk = da.diff_offline(&db, req.clone()).unwrap();
    assert_eq!((fast.added, fast.removed, fast.modified, fast.unchanged), (0, 0, 1, 1));
    assert_eq!(
        (disk.summary.added, disk.summary.removed, disk.summary.modified, disk.summary.unchanged),
        (0, 0, 1, 1)
    );
    let fc = file("ID\tTexto\n1\t\"uno\ndos\"\n".as_bytes());
    let fd = file("ID||Texto\n1||\"uno\ntres\"\n".as_bytes());
    let dc = load(&fc, explicit("\t"));
    let dd = load(&fd, explicit("||"));
    let het = dc.diff_offline(&dd, req).unwrap();
    assert_eq!(het.summary.modified, 1);
    assert_eq!(het.page("all", 0).unwrap()[0].changes[0].after, "uno\ntres");
}

#[test]
fn detect_randomized_differential_matches_independent_reader() {
    // T: 100 deterministic random multiline CSVs verified cell-for-cell.
    let mut seed = 0x2020_d37e_c700_u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed
    };
    let quote_field = |s: &str, sep: char| -> String {
        if s.contains(sep) || s.contains(['"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_owned()
        }
    };
    let seps = [',', ';', '\t', '|', ' '];
    for trial in 0..100usize {
        let sep = seps[trial % seps.len()];
        let cols = 2 + ((next() >> 32) % 6) as usize;
        let rows = 1 + ((next() >> 32) % 45) as usize;
        let eol = if (next() >> 32) % 2 == 0 { "\n" } else { "\r\n" };
        let header: Vec<String> = (0..cols)
            .map(|c| {
                if c == 1 && (next() >> 32) % 3 == 0 {
                    format!("Col {c}\nDetalle")
                } else {
                    format!("C{c}")
                }
            })
            .collect();
        let mut csv_text = String::new();
        for (c, name) in header.iter().enumerate() {
            if c > 0 {
                csv_text.push(sep);
            }
            csv_text.push_str(&quote_field(name, sep));
        }
        csv_text.push_str(eol);
        for r in 0..rows {
            for c in 0..cols {
                if c > 0 {
                    csv_text.push(sep);
                }
                let val = if c == 0 {
                    format!("R{r}")
                } else if sep == ' ' {
                    // Valid space-delimited cells must not be empty in literal mode
                    // on every single row; keep clean tokens or quoted multi-word values.
                    match (next() >> 32) % 4 {
                        0 => format!("v{r}_{c}"),
                        1 => format!("\"a b{eol}c d\""),
                        2 => format!("12,3{c}"),
                        _ => format!("10:2{c}"),
                    }
                } else {
                    match (next() >> 32) % 5 {
                        0 => format!("texto con varios espacios {r}"),
                        1 => format!("linea uno{eol}linea dos{eol}linea tres"),
                        2 => format!("con \"comillas\" y {sep} dentro"),
                        3 => String::new(),
                        _ => format!("{}", r * 10 + c),
                    }
                };
                csv_text.push_str(&quote_field(&val, sep));
            }
            csv_text.push_str(eol);
        }
        let f = file(csv_text.as_bytes());
        let doc = load(&f, Format::default());
        let expected_sep = sep.to_string();
        assert_eq!(
            doc.info().format.separator.as_deref(),
            Some(expected_sep.as_str()),
            "trial={trial} sep={sep:?} cols={cols} rows={rows}\n{csv_text}"
        );
        // Compare cell-for-cell with independent csv::ReaderBuilder using known sep.
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(sep as u8)
            .has_headers(true)
            .from_reader(csv_text.as_bytes());
        let exp_hdr: Vec<String> = rdr.headers().unwrap().iter().map(str::to_owned).collect();
        let got_hdr: Vec<String> = doc.info().columns.iter().map(|c| c.name.clone()).collect();
        assert_eq!(got_hdr, exp_hdr, "trial={trial} header mismatch");
        assert_eq!(doc.status().total, rows as u64, "trial={trial} row count mismatch");
        for (i, rec) in rdr.records().enumerate() {
            let exp: Vec<String> = rec.unwrap().iter().map(str::to_owned).collect();
            assert_eq!(doc.row_values(i as u64).unwrap(), exp, "trial={trial} row={i}");
        }
    }
}

#[test]
fn preview_reports_conflicting_delimiters_only_in_automatic_mode() {
    let f = file(b"a,b;c\n1,2;3\n4,5;6\n");
    let preview = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    let report = preview.detection.unwrap();
    assert_eq!(report.confidence, "low");
    assert_eq!(report.alternative.as_deref(), Some(";"));
    assert_eq!(report.records, 3);
    let manual = Document::preview(Some(f.path().into()), explicit(";")).unwrap();
    assert!(manual.detection.is_none());
    let f = file(b"ID;Valor\n1;a\n2;b\n3;c\n");
    let report = Document::preview(Some(f.path().into()), Format::default())
        .unwrap()
        .detection
        .unwrap();
    assert_eq!(report.confidence, "high");
    assert!(report.alternative.is_none());
}

#[test]
fn doubled_separator_warns_and_literal_header_is_reserved() {
    let f = file(b"a||c\n1||2\n3||4\n5||6\n");
    let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    let detection = p.detection.unwrap();
    assert_eq!(detection.confidence, "low");
    assert_eq!(detection.alternative.as_deref(), Some("|"));
    let f = file(b"id,,Columna 2\n1,val,text\n");
    let doc = load(&f, explicit(","));
    let cols = doc.info().columns;
    assert_ne!(cols[1].name, cols[2].name);
    assert_eq!(cols[2].name, "Columna 2");
}
