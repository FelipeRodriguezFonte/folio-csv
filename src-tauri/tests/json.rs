use folio_csv::engine::Structure::AddColumn;
use folio_csv::engine::{Document, Format, SaveOptions};
use folio_csv::filter::Query;
use serde_json::Value;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use tempfile::Builder;

fn temp_with_ext(ext: &str, bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut f = Builder::new().suffix(ext).tempfile().unwrap();
    f.write_all(bytes).unwrap();
    f
}

fn load(path: &std::path::Path, format: Format) -> Arc<Document> {
    let d = Document::open(Some(path.to_owned()), format).unwrap();
    for _ in 0..2000 {
        let s = d.status();
        assert!(s.error.is_none(), "{:?}", s.error);
        if s.ready {
            return d;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("index timeout")
}

#[test]
fn flatten_respects_max_depth_3_and_toggle() {
    let raw = br#"[
        {"a":{"b":{"c":{"d":4}}},"vacio":{},"tags":["x","y"],"n":null}
    ]"#;
    let f = temp_with_ext(".json", raw);

    let p_flat = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(p_flat.format.kind.as_deref(), Some("json"));
    assert_eq!(p_flat.format.flatten, Some(true));
    assert_eq!(p_flat.columns, ["a.b.c", "n", "tags", "vacio"]);
    assert_eq!(p_flat.rows[0], [r#"{"d":4}"#, "", r#"["x","y"]"#, "{}"]);

    let d_flat = load(f.path(), Format::default());
    assert_eq!(d_flat.status().total, 1);
    assert_eq!(
        d_flat.row_values(0).unwrap(),
        [r#"{"d":4}"#, "", r#"["x","y"]"#, "{}"]
    );

    let no_flat_fmt = Format {
        flatten: Some(false),
        ..Default::default()
    };
    let p_raw = Document::preview(Some(f.path().into()), no_flat_fmt.clone()).unwrap();
    assert_eq!(p_raw.format.flatten, Some(false));
    assert_eq!(p_raw.columns, ["a", "n", "tags", "vacio"]);
    assert_eq!(
        p_raw.rows[0][0],
        r#"{"b":{"c":{"d":4}}}"#
    );

    let d_raw = load(f.path(), no_flat_fmt);
    assert_eq!(d_raw.cell(0, 0).unwrap(), r#"{"b":{"c":{"d":4}}}"#);
}

#[test]
fn late_keys_are_discovered_across_full_json_stream() {
    let mut lines = String::new();
    for i in 0..500 {
        if i == 499 {
            lines.push_str(r#"{"id":499,"extra":{"nota":"tardía"}}"#);
        } else {
            lines.push_str(&format!(r#"{{"id":{i}}}"#));
        }
        lines.push('\n');
    }
    let f = temp_with_ext(".jsonl", lines.as_bytes());
    let d = load(f.path(), Format::default());
    assert_eq!(d.info().format.kind.as_deref(), Some("jsonl"));
    assert_eq!(d.status().total, 500);
    let cols: Vec<_> = d.info().columns.into_iter().map(|c| c.name).collect();
    assert_eq!(cols, ["id", "extra.nota"]);
    assert_eq!(d.cell(0, 1).unwrap(), "");
    assert_eq!(d.cell(499, 1).unwrap(), "tardía");
}

#[test]
fn api_wrapper_unwraps_even_when_preview_truncated_and_jsonl_does_not() {
    let mut items = Vec::new();
    for i in 0..2000 {
        items.push(format!(
            r#"{{"id":{i},"ciudad":"{}","desc":"{}"}}"#,
            if i % 2 == 0 { "Madrid" } else { "Vigo" },
            "x".repeat(120)
        ));
    }
    let wrapper = format!(r#"{{"total":2000,"meta":{{"ok":true}},"data":[{}]}}"#, items.join(","));
    let f = temp_with_ext(".json", wrapper.as_bytes());
    let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(p.format.kind.as_deref(), Some("json"));
    assert!(!p.incomplete);
    assert_eq!(p.columns, ["ciudad", "desc", "id"]);
    assert_eq!(p.rows.len(), 6);
    assert_eq!(p.rows[0][0], "Madrid");

    // Wrapper whose first item exceeds the 128 KiB preview window must flag incomplete.
    let huge_wrapper = format!(
        r#"{{"total":1,"data":[{{"id":1,"blob":"{}"}}]}}"#,
        "x".repeat(140_000)
    );
    let fh = temp_with_ext(".json", huge_wrapper.as_bytes());
    let ph = Document::preview(Some(fh.path().into()), Format::default()).unwrap();
    assert_eq!(ph.format.kind.as_deref(), Some("json"));
    assert!(ph.incomplete);
    assert!(ph.rows.is_empty());

    let d = load(f.path(), Format::default());
    assert_eq!(d.status().total, 2000);
    assert_eq!(d.cell(1999, 0).unwrap(), "Vigo");

    // In JSONL, each line is a record: nested arrays of objects must stay compact JSON.
    let ndjson = concat!(
        r#"{"id":1,"items":[{"sku":"A"}]}"#, "\n",
        r#"{"id":2,"items":[{"sku":"B"}]}"#, "\n",
    );
    let f2 = temp_with_ext(".jsonl", ndjson.as_bytes());
    let d2 = load(f2.path(), Format::default());
    assert_eq!(d2.status().total, 2);
    assert_eq!(
        d2.info().columns.into_iter().map(|c| c.name).collect::<Vec<_>>(),
        ["id", "items"]
    );
    assert_eq!(d2.cell(0, 1).unwrap(), r#"[{"sku":"A"}]"#);
}

#[test]
fn csv_starting_with_bracket_or_brace_is_not_misdetected_as_json() {
    let f1 = temp_with_ext(".csv", b"[ID];Nombre\n1;Ana\n2;Luis\n");
    let d1 = load(f1.path(), Format::default());
    assert!(d1.info().format.kind.is_none());
    assert_eq!(d1.info().columns[0].name, "[ID]");
    assert_eq!(d1.status().total, 2);

    let f2 = temp_with_ext(".csv", b"{clave};valor\n1;2\n3;4\n");
    let d2 = load(f2.path(), Format::default());
    assert!(d2.info().format.kind.is_none());
    assert_eq!(d2.info().columns[0].name, "{clave}");
    assert_eq!(d2.status().total, 2);
}

#[test]
fn utf16le_json_with_emoji_preview_and_open() {
    let text = "\u{FEFF}[{\"id\":1,\"nota\":\"🚀 Café\"},{\"id\":2,\"nota\":\"Peña\"}]";
    let mut bytes = Vec::new();
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let f = temp_with_ext(".json", &bytes);
    let p = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(p.format.encoding.as_deref(), Some("UTF-16LE"));
    assert_eq!(p.format.kind.as_deref(), Some("json"));
    assert_eq!(p.rows[0][1], "🚀 Café");

    let d = load(f.path(), Format::default());
    assert_eq!(d.info().format.encoding.as_deref(), Some("UTF-16LE"));
    assert_eq!(d.row_values(0).unwrap(), ["1", "🚀 Café"]);
    assert_eq!(d.row_values(1).unwrap(), ["2", "Peña"]);
}

#[test]
fn export_json_and_jsonl_parses_typed_values_safely_and_roundtrips() {
    let csv = concat!(
        "id;zip;ok;no;empty;neg;comma;tags;obj;broken\n",
        "42;08001;true;false;;-3.5;500,00;\"[\"\"vip\"\",\"\"web\"\"]\";\"{\"\"d\"\":4}\";{roto\n",
        "99;01002;false;true;x;12;10,00;[];{};texto\n",
    );
    let f = temp_with_ext(".csv", csv.as_bytes());
    let d = load(f.path(), Format::default());
    let dir = tempfile::tempdir().unwrap();

    let out_json = dir.path().join("all.json");
    assert_eq!(
        d.save_with(
            &out_json,
            SaveOptions {
                format: Some("json".into()),
                ..Default::default()
            },
        )
        .unwrap(),
        2
    );
    let parsed: Vec<Value> =
        serde_json::from_slice(&std::fs::read(&out_json).unwrap()).unwrap();
    assert_eq!(parsed.len(), 2);
    let first = &parsed[0];
    assert_eq!(first["id"], serde_json::json!(42));
    assert_eq!(first["zip"], serde_json::json!("08001")); // leading zero stays string
    assert_eq!(first["ok"], serde_json::json!("true"));
    assert_eq!(first["no"], serde_json::json!("false"));
    assert!(first["empty"].is_null());
    assert_eq!(first["neg"], serde_json::json!(-3.5));
    assert_eq!(first["comma"], serde_json::json!("500,00"));
    assert_eq!(first["tags"], serde_json::json!(r#"["vip","web"]"#));
    assert_eq!(first["obj"], serde_json::json!(r#"{"d":4}"#));
    assert_eq!(first["broken"], serde_json::json!("{roto"));

    // Filtered + column subset export to JSONL + reopen round-trip.
    let q: Query =
        serde_json::from_str(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"42"}]}]}"#)
            .unwrap();
    assert_eq!(d.query(q, None).unwrap().count, 1);
    let out_jsonl = dir.path().join("subset.jsonl");
    assert_eq!(
        d.save_with(
            &out_jsonl,
            SaveOptions {
                filtered: true,
                columns: Some(vec![0, 1, 7]),
                format: Some("jsonl".into()),
                ..Default::default()
            },
        )
        .unwrap(),
        1
    );
    let reopened = load(&out_jsonl, Format::default());
    assert_eq!(reopened.status().total, 1);
    assert_eq!(
        reopened.row_values(0).unwrap(),
        ["42", r#"["vip","web"]"#, "08001"]
    );

    // Invalid export format fails cleanly.
    assert!(d
        .save_with(
            &dir.path().join("bad.xml"),
            SaveOptions {
                format: Some("xml".into()),
                ..Default::default()
            },
        )
        .is_err());
}

#[test]
fn malformed_and_empty_json_return_clear_errors() {
    for raw in [&b"[]"[..], &b"{}"[..], &b"[{\"a\":1}, invalid]"[..], &b"{\"a\":"[..]] {
        let f = temp_with_ext(".json", raw);
        assert!(Document::open(Some(f.path().into()), Format::default()).is_err());
    }
    let bad_lines = temp_with_ext(".jsonl", b"{\"a\":1}\n{roto}\n");
    assert!(Document::open(Some(bad_lines.path().into()), Format::default()).is_err());
}

#[test]
fn jsonl_supports_filter_stats_edit_add_column_undo_and_csv_bom_export() {
    let raw = concat!(
        r#"{"id":1,"ciudad":"Madrid","importe":100}"#, "\n",
        r#"{"id":2,"ciudad":"Vigo","importe":200}"#, "\n",
        r#"{"id":3,"ciudad":"Madrid","importe":300}"#, "\n",
    );
    let f = temp_with_ext(".jsonl", raw.as_bytes());
    let d = load(f.path(), Format::default());

    let q: Query =
        serde_json::from_str(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"Madrid"}]}]}"#)
            .unwrap();
    assert_eq!(d.query(q, None).unwrap().count, 2);

    let st = d.stats(2).unwrap();
    assert_eq!(st.numeric_count, 2);
    assert!((st.sum.unwrap() - 400.0).abs() < 1e-9);

    d.edit(0, 2, "150".into()).unwrap();
    assert!((d.stats(2).unwrap().sum.unwrap() - 450.0).abs() < 1e-9);
    d.history(false).unwrap();
    assert!((d.stats(2).unwrap().sum.unwrap() - 400.0).abs() < 1e-9);

    d.structure(AddColumn {
        at: 3,
        name: "origen".into(),
        initial: "api".into(),
    })
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let out_csv = dir.path().join("madrid.csv");
    assert_eq!(
        d.save_with(
            &out_csv,
            SaveOptions {
                filtered: true,
                bom: true,
                ..Default::default()
            },
        )
        .unwrap(),
        2
    );
    let bytes = std::fs::read(&out_csv).unwrap();
    assert!(bytes.starts_with(b"\xef\xbb\xbf"));
    let text = std::str::from_utf8(&bytes[3..]).unwrap();
    assert!(text.contains("ciudad,id,importe,origen"));
    assert!(text.contains("Madrid,1,100,api"));
    assert!(text.contains("Madrid,3,300,api"));
}

#[test]
fn literal_paths_and_duplicate_headers_are_never_overwritten() {
    let f = temp_with_ext(
        ".json",
        br#"[{"a":{"b":"nested"},"a.b":"literal"},{"a.b":"later"}]"#,
    );
    let doc = load(f.path(), Format::default());
    let preview = Document::preview(Some(f.path().into()), Format::default()).unwrap();
    assert_eq!(preview.columns, ["a.b", r"a\.b"]);
    assert_eq!(doc.row_values(0).unwrap(), ["nested", "literal"]);
    assert_eq!(doc.row_values(1).unwrap(), ["", "later"]);
    let csv = temp_with_ext(".csv", b"id,id,id (2),id\n1,2,3,4\n");
    let doc = load(csv.path(), Format::default());
    let dir = tempfile::tempdir().unwrap();
    for format in ["json", "jsonl"] {
        let path = dir.path().join(format);
        doc.save_with(
            &path,
            SaveOptions {
                format: Some(format.into()),
                ..Default::default()
            },
        )
        .unwrap();
        let exported: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let value = if format == "json" {
            &exported[0]
        } else {
            &exported
        };
        assert_eq!(
            value,
            &serde_json::json!({"id":1, "id (3)":2, "id (2)":3, "id (4)":4})
        );
    }
}

#[test]
fn rejects_content_after_json_root_in_preview_and_on_open() {
    for s in [
        r#"[{"id":1}] basura"#,
        r#"[{"id":1}][{"id":2}]"#,
        r#"{"id":1} basura"#,
    ] {
        let f = temp_with_ext(".json", s.as_bytes());
        assert!(Document::preview(Some(f.path().into()), Format::default()).is_err());
        assert!(Document::open(Some(f.path().into()), Format::default()).is_err());
    }
}

#[test]
fn json_root_mode_preserves_nested_object_arrays_and_long_scalar_lists() {
    let raw = br#"{"id":1,"tags":[1,2,3,4,5,6,7],"productos":[{"x":3}]}"#;
    let f = temp_with_ext(".json", raw);
    let fmt = Format {
        kind: Some("json_root".into()),
        ..Default::default()
    };
    let preview = Document::preview(Some(f.path().into()), fmt.clone()).unwrap();
    assert_eq!(preview.rows[0], ["1", r#"[{"x":3}]"#, "[1,2,3,4,5,6,7]"]);
    let doc = load(f.path(), fmt);
    assert_eq!(doc.row_values(0).unwrap(), preview.rows[0]);
    assert_eq!(doc.info().format.kind.as_deref(), Some("json_root"));
    let large = format!(
        r#"{{"tags":[1,2,3,4,5,6,7],"data":[{{"id":1}},{{"id":2,"blob":"{}"}}]}}"#,
        "x".repeat(150_000)
    );
    let large = temp_with_ext(".json", large.as_bytes());
    let sample = Document::preview(Some(large.path().into()), Format::default()).unwrap();
    assert_eq!(sample.rows[0], ["1"]);
    assert!(sample.incomplete);
}

#[test]
fn windows1252_json_preview_and_stream_match_across_buffers() {
    let a = temp_with_ext(".dat", b"[{\"city\":\"M\xe1laga\"}]");
    let preview = Document::preview(Some(a.path().into()), Format::default()).unwrap();
    assert_eq!(preview.rows[0][0], "Málaga");
    assert_eq!(
        load(a.path(), Format::default()).cell(0, 0).unwrap(),
        "Málaga"
    );
    for ext in [".json", ".jsonl"] {
        let mut raw = b"{\"ciudad\":\"M\xe1laga\",\"texto\":\"".to_vec();
        raw.extend_from_slice(&[0x80; 70_000]);
        raw.extend_from_slice(b"\"}\n");
        let f = temp_with_ext(ext, &raw);
        let preview = Document::preview(Some(f.path().into()), Format::default()).unwrap();
        assert_eq!(preview.rows[0][0], "Málaga");
        assert_eq!(preview.format.encoding.as_deref(), Some("Windows-1252"));
        let doc = load(f.path(), preview.format);
        assert_eq!(doc.cell(0, 0).unwrap(), "Málaga");
        assert_eq!(doc.cell(0, 1).unwrap(), "€".repeat(70_000));
    }
}

#[test]
fn literal_dots_and_backslashes_keep_their_names_when_unambiguous() {
    let f = temp_with_ext(
        ".json",
        br#"[{"cliente.id":1,"ruta\\archivo":"x","libre\\.y":3}]"#,
    );
    for flatten in [true, false] {
        let fmt = Format {
            flatten: Some(flatten),
            ..Default::default()
        };
        let p = Document::preview(Some(f.path().into()), fmt.clone()).unwrap();
        assert_eq!(p.columns, ["cliente.id", r"libre\.y", r"ruta\archivo"]);
        let doc = load(f.path(), fmt);
        let names: Vec<_> = doc.info().columns.into_iter().map(|c| c.name).collect();
        assert_eq!(names, p.columns);
        assert_eq!(doc.row_values(0).unwrap(), ["1", "3", "x"]);
    }
}

#[test]
fn io4_utf8_split_at_json_sample_boundary() {
    for (ext, kind, first) in [
        (".jsonl", "jsonl", "{\"v\":\"ok\"}\n"),
        (".json", "json_root", ""),
    ] {
        let mut raw = format!("{first}{{\"v\":\"");
        raw.push_str(&"a".repeat(128 * 1024 - raw.len() - 1));
        raw.push_str("🚀\"}\n");
        let f = temp_with_ext(ext, raw.as_bytes());
        let fmt = Format {
            kind: Some(kind.into()),
            ..Default::default()
        };
        let p = Document::preview(Some(f.path().into()), fmt.clone()).unwrap();
        assert!(p.incomplete);
        let d = load(f.path(), fmt);
        assert!(d.row_values(d.status().total - 1).unwrap()[0].ends_with('🚀'));
    }
}

#[test]
fn json_depth_matches_preview_open_and_reopen_for_sparse_records() {
    let rows = [
        r#"{"a":{"b":{"c":{"d":4}}},"a!":1,"tags":["x"]}"#,
        r#"{"z":{},"a.b.c.d":5}"#,
    ];
    for (ext, raw) in [
        (".json", format!(r#"{{"data":[{}]}}"#, rows.join(","))),
        (".jsonl", rows.join("\n")),
    ] {
        let f = temp_with_ext(ext, raw.as_bytes());
        for depth in [1, 2, 3, 4, 8] {
            let format = Format {
                json_depth: Some(depth),
                ..Default::default()
            };
            let preview = Document::preview(Some(f.path().into()), format).unwrap();
            let doc = load(f.path(), preview.format.clone());
            assert_eq!(doc.info().format.json_depth, Some(depth));
            let names: Vec<_> = doc.info().columns.into_iter().map(|c| c.name).collect();
            assert_eq!(names, preview.columns);
            for (i, row) in preview.rows.iter().enumerate() {
                assert_eq!(&doc.row_values(i as u64).unwrap(), row);
            }
            if depth >= 4 {
                assert_eq!(names, ["a!", "a.b.c.d", "tags", r"a\.b\.c\.d", "z"]);
                assert_eq!(preview.rows[0], ["1", "4", r#"["x"]"#, "", ""]);
                assert_eq!(preview.rows[1], ["", "", "", "5", "{}"]);
            }
        }
    }
}

#[test]
fn invalid_json_depth_is_rejected_before_import() {
    let f = temp_with_ext(".json", br#"[{"id":1}]"#);
    for depth in [0, 9] {
        let format = Format {
            json_depth: Some(depth),
            ..Default::default()
        };
        assert!(Document::preview(Some(f.path().into()), format.clone()).is_err());
        assert!(Document::open(Some(f.path().into()), format).is_err());
    }
}

#[test]
fn jsonl_errors_report_physical_lines_and_character_columns() {
    for suffix in [String::new(), format!("\n{}", " ".repeat(200_000))] {
        let raw = format!("{{\"id\":1}}\r\n \r\n  {{\"ñ\":?}}{suffix}");
        let f = temp_with_ext(".jsonl", raw.as_bytes());
        for error in [
            Document::preview(Some(f.path().into()), Format::default()).err().unwrap(),
            Document::open(Some(f.path().into()), Format::default()).err().unwrap(),
        ] {
            assert!(error.contains("línea 3, columna 8"), "{error}");
        }
    }
}

#[test]
fn invalid_json_before_preview_boundary_is_not_incomplete() {
    let data = format!("[{{\"bad\": ???}},{{\"long\":\"{}\"}}]", "x".repeat(200000));
    let f = temp_with_ext(".json", data.as_bytes());
    assert!(Document::preview(Some(f.path().to_owned()), Format::default()).is_err());
}

#[test]
fn preserve_non_roundtripping_csv_literals() {
    let raw = [
        "1E2",
        " 42 ",
        "-0",
        "true",
        "[1,2]",
        "1e-400",
        "900719925474099.99",
        "1,234",
    ];
    let data = format!(
        "k;v\n{}",
        raw.iter().map(|s| format!("1;{s}\n")).collect::<String>()
    );
    let f = temp_with_ext(".csv", data.as_bytes());
    let doc = load(
        f.path(),
        Format {
            separator: Some(";".into()),
            ..Default::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.json");
    doc.save_with(
        &path,
        SaveOptions {
            format: Some("json".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let rows: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    for (i, s) in raw.iter().enumerate() {
        assert_eq!(rows[i]["v"].as_str(), Some(*s));
    }
}

#[test]
fn structured_scientific_numbers_remain_numbers() {
    let input = temp_with_ext(".json", br#"[{"x":1e20,"y":1e-6}]"#);
    let doc = load(input.path(), Format::default());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("numbers.json");
    doc.save_with(&path, SaveOptions {
        format: Some("json".into()),
        ..Default::default()
    }).unwrap();
    let rows: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(rows[0]["x"].as_f64(), Some(1e20));
    assert_eq!(rows[0]["y"].as_f64(), Some(1e-6));
}
