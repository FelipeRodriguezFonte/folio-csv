use folio_csv::{
    engine::{Document, Format, Sort},
    filter::Query,
};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use tempfile::NamedTempFile;

fn open(bytes: &[u8], format: Format) -> (NamedTempFile, Arc<Document>) {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(bytes).unwrap();
    let d = Document::open(Some(f.path().to_owned()), format).unwrap();
    for _ in 0..500 {
        if d.status().ready {
            return (f, d);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("index timeout");
}
fn q(s: &str) -> Query {
    serde_json::from_str(s).unwrap()
}

#[test]
fn random_page_quotes_edits_undo_and_save() {
    let mut data = "\u{FEFF}id;nombre;nota\r\n".to_string();
    for i in 0..33000 {
        data.push_str(&format!("{i};Gómez;\"uno;dos\r\ntres\"\r\n"));
    }
    let (f, d) = open(data.as_bytes(), Format::default());
    assert_eq!(d.status().total, 33000);
    assert_eq!(d.info().columns[0].name, "id");
    for i in [0, 63, 64, 127, 255, 256, 32891, 32999] {
        let rows = d.page(i, 2, 0, 3).unwrap();
        assert_eq!(
            rows[0].cells,
            vec![i.to_string(), "Gómez".into(), "uno;dos\r\ntres".into()]
        );
    }
    d.edit(64, 1, "Æsar;\n\"Hola\"".into()).unwrap();
    d.edit(64, 0, "10500".into()).unwrap();
    assert_eq!(d.history(false).unwrap().changes, 1);
    assert_eq!(d.cell(64, 0).unwrap(), "64");
    assert_eq!(d.history(true).unwrap().changes, 2);
    let status = d.query(q(r#"{"search":"Æsar"}"#), None).unwrap();
    assert_eq!(status.count, 1);
    assert_eq!(d.page(0, 20, 0, 3).unwrap()[0].id, 64);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("export.csv");
    assert_eq!(d.save(&dest, true).unwrap(), 1);
    let exported = Document::open(
        Some(dest),
        Format {
            separator: Some(";".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(exported.cell(0, 1).unwrap(), "Æsar;\n\"Hola\"");
    assert_eq!(exported.cell(0, 0).unwrap(), "10500");
    assert!(d.save(f.path(), false).is_err());
    assert_eq!(std::fs::read(f.path()).unwrap(), data.as_bytes());
}
#[test]
fn numeric_sort_and_filters() {
    let (_f, d) = open(
        b"id;cost;country\n7;32,1;MX\n6;9,5;MX\n5;7,75;ES\n4;117;MX\n3;9,5;MX\n",
        Format::default(),
    );
    let state=d.query(q(r#"{"groups":[{"rules":[{"column":2,"op":"eq","value":"mx"},{"column":1,"op":"between","value":"9","value2":"50"}]}]}"#),Some(Sort{column:1,desc:false})).unwrap();
    assert_eq!(state.count, 3);
    assert_eq!(
        d.page(0, 10, 0, 3)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [1, 4, 0]
    );
    assert!(d
        .query(
            q(r#"{"groups":[{"rules":[{"column":1,"op":"regex","value":"["}]}]}"#),
            None
        )
        .is_err());
    assert_eq!(d.status().count, 3);
    d.query(Query::default(), None).unwrap();
    assert_eq!(d.status().count, 5);
}
#[test]
fn encoding_ragged_no_header_and_long_cells() {
    let (_f, d) = open(
        b"Mu\xf1oz\t1\nZapatero\t2\textra\n",
        Format {
            no_header: true,
            ..Default::default()
        },
    );
    assert_eq!(d.info().format.encoding.as_deref(), Some("Windows-1252"));
    assert_eq!(d.cell(0, 0).unwrap(), "Muñoz");
    assert_eq!(d.status().width, 3);
    d.edit(0, 2, "otra".into()).unwrap();
    assert_eq!(d.page(0, 2, 1, 3).unwrap()[0].cells, ["1", "otra"]);
    let huge = "高".repeat(9000);
    let (_, d2) = open(format!("a,b\n1,{huge}").as_bytes(), Format::default());
    // Drop of NamedTempFile simulates deletion while a document is open.
    assert!(d2.page(0, 1, 0, 2).is_err());
    let (_keep, d3) = open(format!("a,b\n1,{huge}").as_bytes(), Format::default());
    assert_eq!(d3.page(0, 1, 0, 2).unwrap()[0].truncated, [1]);
    assert_eq!(d3.cell(0, 1).unwrap(), huge);
}
#[test]
fn checks_disk_change_and_empty() {
    let (mut f, d) = open(b"a,b\n1,2\n", Format::default());
    f.write_all(b"3,4\n").unwrap();
    assert!(d.page(0, 5, 0, 2).is_err());
    let empty = NamedTempFile::new().unwrap();
    assert!(Document::open(Some(empty.path().to_owned()), Format::default()).is_err());
}

#[test]
fn edits_reposition_or_remove_and_undo_in_sorted_results() {
    let (_f, d) = open(
        b"id;num;state\nA;6;OK\nB;2;OK\nC;9;OK\nD;5;KO\n",
        Format::default(),
    );
    let query = q(r#"{"groups":[{"rules":[{"column":2,"op":"eq","value":"ok"}]}]}"#);
    for desc in [false, true] {
        d.query(query.clone(), Some(Sort { column: 1, desc }))
            .unwrap();
        let order = || {
            d.page(0, 20, 0, 1)
                .unwrap()
                .iter()
                .map(|r| r.cells[0].as_str())
                .collect::<String>()
        };
        assert_eq!(order(), if desc { "CAB" } else { "BAC" });
        d.edit(0, 1, "1".into()).unwrap();
        assert_eq!(order(), if desc { "CBA" } else { "ABC" });
        d.edit(2, 2, "KO".into()).unwrap();
        assert_eq!(order(), if desc { "BA" } else { "AB" });
        d.edit(3, 2, "OK".into()).unwrap();
        assert_eq!(order(), if desc { "DBA" } else { "ABD" });
        d.history(false).unwrap();
        d.history(false).unwrap();
        d.history(false).unwrap();
        assert_eq!(order(), if desc { "CAB" } else { "BAC" });
    }
}
#[test]
fn filtered_edit_empty_results_and_restore() {
    let (_f, d) = open(b"n,flag\n1,ok\n2,no\n", Format::default());
    d.query(q(r#"{"search":"ok"}"#), None).unwrap();
    assert_eq!(d.edit(0, 1, "no".into()).unwrap().count, 0);
    assert_eq!(d.history(false).unwrap().count, 1);
    assert_eq!(d.history(true).unwrap().count, 0);
    assert_eq!(d.edit(1, 1, "ok".into()).unwrap().count, 1);
    assert_eq!(d.page(0, 1, 0, 2).unwrap()[0].id, 1);
}

#[test]
fn parallel_and_incremental_keep_record_boundaries_and_original_order() {
    // Exercise both sides of each 65,536-record work unit, including a literal
    // BOM on a seek boundary, CRLFs inside fields and consecutive matches.
    let mut data = "id;estado;nota\r\n".to_string();
    let ids = [0, 63, 64, 65535, 65536, 65537, 131071, 131072, 131080];
    for i in 0..=131080 {
        let state = if ids.contains(&i) { "Sí" } else { "No" };
        let prefix = if i == 65536 { "\u{feff}" } else { "" };
        data.push_str(&format!("{prefix}{i};{state};\"a;\"\"b\"\"\r\nfin\"\r\n"));
    }
    let (_f, d) = open(data.as_bytes(), Format::default());
    let base = q(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"sí"}]}]}"#);
    let status = d.query(base.clone(), None).unwrap();
    let execution = status.execution.unwrap();
    assert_eq!(execution.candidates, 131081);
    assert_eq!(status.count, ids.len() as u64);
    if std::thread::available_parallelism().is_ok_and(|n| n.get() > 1) {
        assert_eq!(execution.mode, "parallel");
        assert!(execution.workers > 1);
    }
    let rows = d.page(0, 20, 0, 3).unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), ids);
    assert_eq!(rows[4].cells[0], "\u{feff}65536");
    assert!(rows.iter().all(|r| r.cells[2] == "a;\"b\"\r\nfin"));
    let mut narrower = base.clone();
    narrower.search = "\u{feff}65536".into();
    let s = d.query(narrower, None).unwrap();
    assert_eq!(s.execution.unwrap().mode, "incremental");
    assert_eq!(s.execution.unwrap().candidates, ids.len() as u64);
    assert_eq!(s.count, 1);
    assert_eq!(d.page(0, 1, 0, 1).unwrap()[0].id, 65536);
    d.query(Query::default(), None).unwrap();
    assert_eq!(
        d.query(base, None).unwrap().execution.unwrap().mode,
        "cache"
    );
}

#[test]
fn narrowing_reuses_the_smallest_safe_set_broadening_restores_omitted_rows() {
    let (_f, d) = open(
        b"id;city\n1;Vigo\n2;Lugo\n3;VIGO\n4;Vigo\n",
        Format::default(),
    );
    let base = q(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"}]}]}"#);
    let narrow = q(
        r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"},{"column":0,"op":"gte","value":"3"}]}]}"#,
    );
    let broader = q(
        r#"{"groups":[{"mode":"any","rules":[{"column":1,"op":"eq","value":"Vigo"},{"column":1,"op":"eq","value":"Lugo"}]}]}"#,
    );
    assert_eq!(d.query(base.clone(), None).unwrap().count, 3);
    let s = d.query(narrow.clone(), None).unwrap();
    assert_eq!(s.execution.unwrap().candidates, 3);
    assert_eq!(s.count, 2);
    let search = Query {
        search: "4".into(),
        ..narrow
    };
    let s = d.query(search, None).unwrap();
    assert_eq!(s.execution.unwrap().candidates, 2);
    assert_eq!(s.count, 1);
    let s = d.query(broader, None).unwrap();
    assert_eq!(s.execution.unwrap().candidates, 4);
    assert_eq!(s.count, 4);
    let s = d
        .query(
            Query {
                case_sensitive: true,
                ..base
            },
            None,
        )
        .unwrap();
    assert_eq!(s.execution.unwrap().candidates, 4);
    assert_eq!(s.count, 2);
    let both = q(
        r#"{"mode":"any","groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"}]},{"rules":[{"column":0,"op":"eq","value":"2"}]}]}"#,
    );
    assert_eq!(d.query(both, None).unwrap().count, 4);
}

#[test]
fn cache_distinguishes_sort_direction_and_restores_file_order_for_refinements() {
    let (_f, d) = open(
        b"id;city\n3;Vigo\n1;Vigo\n2;Vigo\n4;Lugo\n",
        Format::default(),
    );
    let base = q(r#"{"search":"Vig"}"#);
    let asc = Some(Sort {
        column: 0,
        desc: false,
    });
    let desc = Some(Sort {
        column: 0,
        desc: true,
    });
    let order = || {
        d.page(0, 10, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    d.query(base.clone(), asc.clone()).unwrap();
    assert_eq!(order(), [1, 2, 0]);
    let s = d.query(base.clone(), desc).unwrap();
    assert_eq!(s.execution.unwrap().mode, "incremental");
    assert_eq!(order(), [0, 2, 1]);
    let s = d.query(base, asc).unwrap();
    assert_eq!(s.execution.unwrap().mode, "cache");
    assert_eq!(order(), [1, 2, 0]);
    let s = d.query(q(r#"{"search":"Vigo"}"#), None).unwrap();
    assert_eq!(s.execution.unwrap().candidates, 3);
    assert_eq!(order(), [0, 1, 2]);
}

#[test]
fn edits_and_disk_changes_never_reuse_stale_results() {
    let (mut f, d) = open(b"id,city\n1,Vigo\n2,Lugo\n", Format::default());
    let query = q(r#"{"search":"Roma"}"#);
    let verify = |count| {
        let s = d.query(query.clone(), None).unwrap();
        assert_eq!(s.count, count);
        assert_eq!(s.execution.unwrap().candidates, 2);
        let hit = d.query(query.clone(), None).unwrap();
        assert_eq!(hit.count, count);
        assert_eq!(hit.execution.unwrap().mode, "cache");
    };
    verify(0);
    let empty = d.query(q(r#"{"search":"Romano"}"#), None).unwrap();
    assert_eq!(empty.execution.unwrap().candidates, 0);
    assert_eq!(empty.count, 0);
    d.edit(1, 1, "Roma".into()).unwrap();
    verify(1);
    d.history(false).unwrap();
    verify(0);
    d.history(true).unwrap();
    verify(1);
    f.write_all(b"3,Roma\n").unwrap();
    assert!(d.query(query, None).is_err());
    assert_eq!(d.status().count, 1);
}

#[test]
fn cache_promotes_used_entries_and_evicts_older_queries() {
    let (_f, d) = open(b"id,name\n0,abc\n1,def\n", Format::default());
    let run = |i| {
        d.query(
            Query {
                search: format!("item-{i}"),
                ..Query::default()
            },
            None,
        )
        .unwrap()
        .execution
        .unwrap()
        .mode
    };
    for i in 0..8 {
        assert_eq!(run(i), "sequential");
    }
    assert_eq!(run(0), "cache");
    assert_eq!(run(8), "sequential");
    assert_eq!(run(0), "cache");
    assert_eq!(run(1), "sequential");
}

#[test]
fn projected_filters_match_full_csv_parsing_across_mixed_blocks() {
    // Includes ordinary blocks, one requiring quote handling, another with a
    // long record, then a short final block. A numeric sort forces full parsing.
    let mut data = "id;city;comment\r\n".to_string();
    let mut ids = Vec::new();
    for i in 0..25001 {
        if i % 200 == 0 {
            data.push_str("\r\n");
        }
        let city = match i {
            8350 => "\"Vigo\"",
            8400 => "\"Vigo;No\"",
            8490 => "\"Vi\ngoo\"",
            _ if i % 400 == 0 => "Vigo",
            _ => "León",
        };
        if city == "Vigo" || i == 8350 {
            ids.push(i);
        }
        let comment = if i == 17000 {
            "a".repeat(9000)
        } else {
            "\"a;\r\nb\"".into()
        };
        data.push_str(&format!("{i};{city};{comment}\r\n"));
    }
    let (_f, d) = open(data.as_bytes(), Format::default());
    let base = q(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Vigo"}]}]}"#);
    let visible = || {
        d.page(0, 256, 0, 3)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    d.query(base.clone(), None).unwrap();
    assert_eq!(visible(), ids);
    let refined = Query {
        search: "a;\r\nb".into(),
        ..base.clone()
    };
    let s = d.query(refined, None).unwrap();
    assert_eq!(s.execution.unwrap().mode, "incremental");
    assert_eq!(visible(), ids);
    // A new document prevents an incremental pass from hiding a false negative.
    let (_g, other) = open(data.as_bytes(), Format::default());
    other
        .query(
            base,
            Some(Sort {
                column: 0,
                desc: false,
            }),
        )
        .unwrap();
    assert_eq!(
        other
            .page(0, 256, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        ids
    );
}

#[test]
fn projected_prefix_respects_bom_ragged_fields_and_non_utf8_files() {
    for (bytes, expected) in [
        ("\u{feff}Vigo;ES;A\nLugo\nVigo;\n".as_bytes(), vec![0, 2]),
        (&b"Vigo;ES;\xf1\nLugo\nVigo;"[..], vec![0, 2]),
    ] {
        let (_f, d) = open(
            bytes,
            Format {
                no_header: true,
                separator: Some(";".into()),
                ..Format::default()
            },
        );
        let s = d
            .query(
                q(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"Vigo"}]}]}"#),
                None,
            )
            .unwrap();
        assert_eq!(s.count, 2);
        let rows = d.page(0, 5, 0, 2).unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), expected);
        let s = d
            .query(
                q(r#"{"groups":[{"rules":[{"column":1,"op":"empty"}]}]}"#),
                None,
            )
            .unwrap();
        assert_eq!(s.count, 2);
    }
}
