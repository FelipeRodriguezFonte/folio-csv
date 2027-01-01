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

use folio_csv::engine::Structure::*;
#[test]
fn structural_edits_keep_identity_and_round_trip_with_filters() {
    let source = b"id;city;cost\r\n1;Vigo;15\r\n2;Lugo;5\r\n3;Vigo;10\r\n";
    let (f, d) = open(source, Format::default());
    d.edit(2, 2, "8".into()).unwrap();
    let filter = q(
        r#"{"mode":"all","groups":[{"mode":"all","rules":[{"column":1,"op":"eq","value":"Vigo"}]}]}"#,
    );
    d.query(
        filter,
        Some(Sort {
            column: 2,
            desc: false,
        }),
    )
    .unwrap();
    let s = d
        .structure(AddColumn {
            at: 1,
            name: "check".into(),
            initial: "uno;dos".into(),
        })
        .unwrap();
    assert_eq!(s.query.groups[0].rules[0].column, 2);
    assert_eq!(s.sort.unwrap().column, 3);
    assert_eq!(s.status.count, 2);
    d.structure(AddRow {
        at: 1,
        values: vec!["4".into(), "a\nb".into(), "Vigo".into(), "9".into()],
    })
    .unwrap();
    let order = || {
        d.page(0, 20, 0, 4)
            .unwrap()
            .into_iter()
            .map(|r| r.cells[0].clone())
            .collect::<String>()
    };
    assert_eq!(order(), "341");
    d.structure(RemoveRow { at: 0 }).unwrap();
    assert_eq!(order(), "34");
    assert_eq!(d.cell(2, 3).unwrap(), "8");
    d.edit_row(0, vec![(0, "0".into()), (2, "León".into())])
        .unwrap();
    assert_eq!(order(), "3");
    d.history(false).unwrap();
    assert_eq!(order(), "34");
    assert_eq!(d.row_values(0).unwrap(), ["4", "a\nb", "Vigo", "9"]);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("view.csv");
    assert_eq!(d.save(&path, true).unwrap(), 2);
    let reopened = Document::open(
        Some(path),
        Format {
            separator: Some(";".into()),
            ..Format::default()
        },
    )
    .unwrap();
    assert_eq!(reopened.info().columns[1].name, "check");
    assert_eq!(
        reopened.row_values(0).unwrap(),
        ["3", "uno;dos", "Vigo", "8"]
    );
    assert_eq!(reopened.row_values(1).unwrap(), ["4", "a\nb", "Vigo", "9"]);
    d.structure(RemoveColumn { at: 2 }).unwrap();
    assert!(d.info().query.groups.is_empty());
    assert!(d.info().sort.is_none());
    assert_eq!(d.status().count, 3);
    let full = tmp.path().join("full.csv");
    assert_eq!(d.save(&full, false).unwrap(), 3);
    assert_eq!(
        std::fs::read_to_string(full).unwrap(),
        "id;check;cost\n4;\"a\nb\";9\n2;\"uno;dos\";5\n3;\"uno;dos\";8\n"
    );
    for _ in 0..5 {
        d.history(false).unwrap();
    }
    assert_eq!(d.status().changes, 0);
    assert_eq!(d.row_values(2).unwrap(), ["3", "Vigo", "10"]);
    for _ in 0..5 {
        d.history(true).unwrap();
    }
    assert_eq!(d.row_values(2).unwrap(), ["3", "uno;dos", "8"]);
    assert_eq!(std::fs::read(f.path()).unwrap(), source);
}
#[test]
fn splice_boundaries_empty_table_and_headerless_export() {
    let (_f, d) = open(b"x,y\n", Format::default());
    assert!(d.structure(RemoveRow { at: 0 }).is_err());
    d.structure(AddRow {
        at: 0,
        values: vec!["a".into()],
    })
    .unwrap();
    d.edit(0, 0, "".into()).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "");
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "a");
    d.structure(RemoveRow { at: 0 }).unwrap();
    assert_eq!(d.status().count, 0);
    assert!(d.cell(0, 0).is_err());
    d.history(false).unwrap();
    assert_eq!(d.row_values(0).unwrap(), ["a", ""]);
    assert!(d
        .structure(AddColumn {
            at: 0,
            name: " X ".into(),
            initial: String::new()
        })
        .is_err());
    d.structure(RemoveColumn { at: 0 }).unwrap();
    assert!(d.structure(RemoveColumn { at: 0 }).is_err());
    let (_g, d) = open(
        b"4,5\n6,7\n",
        Format {
            no_header: true,
            ..Default::default()
        },
    );
    d.structure(AddColumn {
        at: 0,
        name: "aux".into(),
        initial: "a".into(),
    })
    .unwrap();
    d.structure(RemoveColumn { at: 2 }).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out.csv");
    d.save(&dest, false).unwrap();
    assert_eq!(std::fs::read_to_string(dest).unwrap(), "a,4\na,6\n");
}
#[test]
fn projected_scans_after_splices_cover_insertions_edits_and_deleted_fields() {
    let mut csv = "id;city;note\r\n".to_string();
    for i in 0..35000 {
        csv.push_str(&format!(
            "{i};{};\"line1\r\nline2\"\r\n",
            if i % 17 == 0 { "Vigo" } else { "Lugo" }
        ));
    }
    let (_f, d) = open(csv.as_bytes(), Format::default());
    d.structure(RemoveRow { at: 0 }).unwrap();
    d.structure(AddRow {
        at: 8191,
        values: vec!["new".into(), "Vigo".into(), "abc".into()],
    })
    .unwrap();
    d.structure(AddRow {
        at: 10000,
        values: vec!["new2".into(), "Vigo".into()],
    })
    .unwrap();
    d.structure(AddColumn {
        at: 0,
        name: "aux".into(),
        initial: "default".into(),
    })
    .unwrap();
    d.edit(22001, 2, "Vigo".into()).unwrap();
    d.edit(8191, 0, "special".into()).unwrap();
    let mut query = q(r#"{"groups":[{"rules":[{"column":2,"op":"eq","value":"Vigo"}]}]}"#);
    let all = d.query(query.clone(), None).unwrap();
    let mut expected: Vec<_> = (1..35000).map(|i| i.to_string()).collect();
    expected.insert(8191, "new".into());
    expected.insert(10000, "new2".into());
    let wanted = expected
        .iter()
        .enumerate()
        .filter(|(i, s)| *i == 22001 || s.parse::<usize>().map_or(true, |n| n % 17 == 0))
        .map(|(_, s)| s.clone())
        .collect::<Vec<_>>();
    assert_eq!(all.count, wanted.len() as u64);
    let got = (0..all.count)
        .step_by(200)
        .flat_map(|i| d.page(i, 200, 1, 2).unwrap())
        .map(|r| r.cells[0].clone())
        .collect::<Vec<_>>();
    assert_eq!(got, wanted);
    query.search = "new".into();
    let s = d.query(query, None).unwrap();
    assert_eq!(s.execution.unwrap().mode, "incremental");
    assert_eq!(s.count, 2);
    let s = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"special"}]}]}"#),
            None,
        )
        .unwrap();
    assert_eq!(s.count, 1);
    assert_eq!(d.page(0, 1, 0, 3).unwrap()[0].id, 8191);
    d.structure(RemoveColumn { at: 2 }).unwrap();
    assert_eq!(d.query(q(r#"{"search":"Vigo"}"#), None).unwrap().count, 0);
}

#[test]
fn parallel_index_and_streaming_fallback_keep_crlf_boundaries() {
    let mut csv = "id;name;note\r\n".to_string();
    for i in 0..110_000 {
        let note = if i == 80000 {
            format!("\"{}\nend\"", "x".repeat(2_200_000))
        } else {
            format!("\"Campo {i}; con \"\"comillas\"\"\r\ny dos líneas de texto\"")
        };
        if i % 131 == 0 {
            csv.push_str("\r\n");
        }
        csv.push_str(&format!("{i};Gómez;{note}\r\n"));
    }
    let (_f, d) = open(csv.as_bytes(), Format::default());
    assert_eq!(d.status().total, 110_000);
    let s = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"gte","value":"99990"}]}]}"#),
            None,
        )
        .unwrap();
    assert_eq!(s.count, 10010);
    for id in (0..110_000)
        .step_by(113)
        .chain([79999, 80000, 80001, 109999])
    {
        assert_eq!(d.cell(id, 0).unwrap(), id.to_string());
        assert_eq!(d.cell(id, 1).unwrap(), "Gómez");
    }
    assert!(d.cell(80000, 2).unwrap().ends_with("\nend"));
    assert_eq!(
        d.page(10009, 1, 0, 2).unwrap()[0].cells,
        ["109999", "Gómez"]
    );
}

#[test]
fn row_splices_match_a_dense_table_with_repeated_undo_redo() {
    let (_f, d) = open(b"id;name\n1;A\n2;B\n3;C\n", Format::default());
    let mut model = vec![String::from("1"), String::from("2"), String::from("3")];
    let actual = || {
        d.page(0, 256, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.cells[0].clone())
            .collect::<Vec<_>>()
    };
    let mut rng = 43usize;
    for i in 0..200 {
        rng = rng.wrapping_mul(65537).wrapping_add(943);
        let before = model.clone();
        if model.is_empty() || rng % 5 < 3 {
            let at = rng % (model.len() + 1);
            let name = format!("n{i}");
            d.structure(AddRow {
                at: at as u64,
                values: vec![name.clone()],
            })
            .unwrap();
            model.insert(at, name);
        } else {
            let at = rng % model.len();
            model.remove(at);
            d.structure(RemoveRow { at: at as u64 }).unwrap();
        }
        assert_eq!(actual(), model);
        d.history(false).unwrap();
        assert_eq!(actual(), before);
        d.history(true).unwrap();
        assert_eq!(actual(), model);
    }
}

#[test]
fn dmy_dates_filter_and_sort_while_slash_codes_never_scramble() {
    let (_f, d) = open(
        b"fecha;codigo\n01/01/2025;ES/MA/0002\n29/02/2024;es/ma/0001\n15/06/2023;AB/ZZ/9999\n10/03/2024;99/99/9999\n",
        Format::default(),
    );
    let info = d.info();
    assert_eq!(info.columns[0].kind, "date");
    assert_eq!(info.columns[1].kind, "text");
    let s = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"between","value":"01/01/2024","value2":"2024-12-31"}]}]}"#),
            Some(Sort {
                column: 0,
                desc: false,
            }),
        )
        .unwrap();
    assert_eq!(s.count, 2);
    let dates: Vec<_> = d
        .page(0, 10, 0, 1)
        .unwrap()
        .into_iter()
        .map(|r| r.cells[0].clone())
        .collect();
    assert_eq!(dates, ["29/02/2024", "10/03/2024"]);
    d.query(
        Query::default(),
        Some(Sort {
            column: 1,
            desc: false,
        }),
    )
    .unwrap();
    let codes: Vec<_> = d
        .page(0, 10, 1, 2)
        .unwrap()
        .into_iter()
        .map(|r| r.cells[0].clone())
        .collect();
    assert_eq!(codes, ["99/99/9999", "AB/ZZ/9999", "es/ma/0001", "ES/MA/0002"]);
}

#[test]
fn workspace_deduplicates_canonical_symlink_opens_while_allowing_reopen_replace() {
    use folio_csv::workspace::{Action, Workspace};
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("Datos.csv");
    std::fs::write(&real, b"a;b\n1;2\n").unwrap();
    #[cfg(unix)]
    let link = {
        let alias = dir.path().join("alias.csv");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        alias
    };
    #[cfg(not(unix))]
    let link = dir.path().join("datos.csv");

    let ws = Workspace::default();
    let first = ws
        .dispatch(Action::Open {
            path: Some(real.clone()),
            format: Format::default(),
            replace: None,
        })
        .unwrap();
    let second = ws
        .dispatch(Action::Open {
            path: Some(link.clone()),
            format: Format::default(),
            replace: None,
        })
        .unwrap();
    assert_eq!(first["id"], second["id"]);

    // Explicit replace (re-reading with different format) creates a new document ID.
    let reopened = ws
        .dispatch(Action::Open {
            path: Some(link),
            format: Format {
                no_header: true,
                ..Default::default()
            },
            replace: Some(first["id"].as_u64().unwrap() as u32),
        })
        .unwrap();
    assert_ne!(first["id"], reopened["id"]);
}

#[test]
fn parallel_index_resumes_after_stray_quote_and_preserves_crlf_and_multibyte_offsets() {
    // > 6.5 MiB with an unquoted stray quote (Monitor 27") early in block 1,
    // forcing sequential recovery and then resuming parallel indexing on later blocks.
    let mut csv = "id||producto||nota\r\n".to_string();
    let total = 150_000u64;
    for i in 0..total {
        let product = if i == 30_000 {
            "Monitor 27\""
        } else {
            "Teclado mecánico"
        };
        csv.push_str(&format!("{i}||{product}||\"Nota {i}\r\nfin\"\r\n"));
    }
    assert!(csv.len() > 6 * 1024 * 1024);
    let (_f, d) = open(
        csv.as_bytes(),
        Format {
            separator: Some("||".into()),
            ..Default::default()
        },
    );
    assert_eq!(d.status().total, total);
    for id in [0, 29_999, 30_000, 30_001, 75_000, 120_000, total - 1] {
        assert_eq!(d.cell(id, 0).unwrap(), id.to_string());
        assert_eq!(d.cell(id, 2).unwrap(), format!("Nota {id}\r\nfin"));
    }
    assert_eq!(d.cell(30_000, 1).unwrap(), "Monitor 27\"");
    let s = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"gte","value":"149990"}]}]}"#),
            None,
        )
        .unwrap();
    assert_eq!(s.count, 10);
}

#[test]
fn save_with_bom_and_visible_columns_subset_and_validation() {
    use folio_csv::engine::SaveOptions;
    let (_f, d) = open(b"id;ciudad;importe\n1;Madrid;10,5\n2;Vigo;20\n", Format::default());
    d.structure(AddColumn {
        at: 1,
        name: "extra".into(),
        initial: "ok".into(),
    })
    .unwrap();
    d.query(
        q(r#"{"groups":[{"rules":[{"column":2,"op":"eq","value":"Vigo"}]}]}"#),
        None,
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    // Invalid column subsets must error cleanly.
    assert!(d
        .save_with(
            &dir.path().join("bad1.csv"),
            SaveOptions {
                columns: Some(vec![]),
                ..Default::default()
            }
        )
        .is_err());
    assert!(d
        .save_with(
            &dir.path().join("bad2.csv"),
            SaveOptions {
                columns: Some(vec![0, 99]),
                ..Default::default()
            }
        )
        .is_err());

    let out = dir.path().join("excel.csv");
    assert_eq!(
        d.save_with(
            &out,
            SaveOptions {
                filtered: true,
                bom: true,
                columns: Some(vec![3, 1]),
                ..Default::default()
            }
        )
        .unwrap(),
        1
    );
    let raw = std::fs::read(&out).unwrap();
    assert!(raw.starts_with(b"\xef\xbb\xbf"));
    assert_eq!(&raw[3..], b"importe;extra\n20;ok\n");
}

#[test]
fn column_stats_covers_numeric_filtered_edited_projected_and_unique_cap() {
    let (_f, d) = open(
        b"city;amount\nMadrid;10,5\nVigo;20\nMadrid;\nBilbao;abc\nVigo;29,5\n",
        Format::default(),
    );
    let st = d.stats(1).unwrap();
    assert_eq!(st.total, 5);
    assert!(!st.filtered);
    assert_eq!(st.non_empty, 4);
    assert_eq!(st.empty, 1);
    assert_eq!(st.numeric_count, 3);
    assert!((st.sum.unwrap() - 60.0).abs() < 1e-9);
    assert!((st.avg.unwrap() - 20.0).abs() < 1e-9);
    assert_eq!(st.min, Some(10.5));
    assert_eq!(st.max, Some(29.5));

    let cities = d.stats(0).unwrap();
    assert_eq!(cities.unique, 3);
    assert!(!cities.unique_capped);
    assert_eq!(
        cities.top,
        vec![
            ("Madrid".into(), 2),
            ("Vigo".into(), 2),
            ("Bilbao".into(), 1),
        ]
    );

    // Filtered stats reflect active view only.
    d.query(
        q(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"Vigo"}]}]}"#),
        None,
    )
    .unwrap();
    let f_st = d.stats(1).unwrap();
    assert!(f_st.filtered);
    assert_eq!(f_st.total, 2);
    assert!((f_st.sum.unwrap() - 49.5).abs() < 1e-9);

    // Added uniform column fast-path and after overriding one cell.
    d.query(Query::default(), None).unwrap();
    d.structure(AddColumn {
        at: 2,
        name: "flag".into(),
        initial: "SI".into(),
    })
    .unwrap();
    let uniform = d.stats(2).unwrap();
    assert_eq!(uniform.unique, 1);
    assert_eq!(uniform.top, vec![("SI".into(), 5)]);
    d.edit(0, 2, "NO".into()).unwrap();
    let mixed = d.stats(2).unwrap();
    assert_eq!(mixed.unique, 2);
    assert_eq!(mixed.top, vec![("SI".into(), 4), ("NO".into(), 1)]);

    // Exceeding 100,000 unique values sets unique_capped honestly and omits top.
    let mut big = String::from("id;val\n");
    for i in 0..100_005u32 {
        big.push_str(&format!("ID-{i};{i}\n"));
    }
    let (_g, big_doc) = open(big.as_bytes(), Format::default());
    let capped = big_doc.stats(0).unwrap();
    assert_eq!(capped.total, 100_005);
    assert!(capped.unique_capped);
    assert_eq!(capped.unique, 100_000);
    assert!(capped.top.is_empty());
}

#[test]
fn multi_column_sort_ties_edit_reposition_and_remove_column() {
    let (_f, d) = open(
        b"id;ciudad;importe\n1;Vigo;10\n2;Madrid;50\n3;Vigo;30\n4;Madrid;20\n5;Vigo;20\n",
        Format::default(),
    );
    let sorts = vec![
        Sort {
            column: 1,
            desc: false,
        },
        Sort {
            column: 2,
            desc: true,
        },
    ];
    let s = d.query_multi(Query::default(), sorts).unwrap();
    assert_eq!(s.count, 5);
    let ids = || {
        d.page(0, 10, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.cells[0].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(), ["2", "4", "3", "5", "1"]);

    // Edit row id=1 (logical index 0) importe from 10 -> 100; moves ahead of row 3 in Vigo group.
    d.edit(0, 2, "100".into()).unwrap();
    assert_eq!(ids(), ["2", "4", "1", "3", "5"]);
    d.history(false).unwrap();
    assert_eq!(ids(), ["2", "4", "3", "5", "1"]);
    d.history(true).unwrap();
    assert_eq!(ids(), ["2", "4", "1", "3", "5"]);

    // Removing the secondary sorted column cleanly resets the sort view.
    d.structure(RemoveColumn { at: 2 }).unwrap();
    assert!(d.info().sorts.is_empty());
    assert!(d.info().sort.is_none());
}

#[test]
fn replace_all_literal_regex_filtered_atomic_undo_and_no_dollar_expansion() {
    use folio_csv::engine::ReplaceRequest;
    let (_f, d) = open(
        b"id;ciudad;nota\n1;Madrid;PED-10\n2;Vigo;PED-20\n3;Madrid;PED-30\n4;Madrid;PED-40\n",
        Format::default(),
    );

    // Dry run must report exact counts without mutating.
    let dry = d
        .replace_all(ReplaceRequest {
            find: "PED-".into(),
            replace: "$1".into(),
            column: Some(2),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(dry.matches, 4);
    assert_eq!(dry.cells, 4);
    assert_eq!(dry.rows, 4);
    assert!(!dry.capped);
    assert_eq!(d.status().changes, 0);

    // Plain replacement with "$1" must NOT expand regex capture groups.
    let lit = d
        .replace_all(ReplaceRequest {
            find: "PED-".into(),
            replace: "$1-".into(),
            column: Some(2),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(lit.cells, 4);
    assert_eq!(d.cell(0, 2).unwrap(), "$1-10");
    assert_eq!(d.cell(1, 2).unwrap(), "$1-20");

    // Single Undo reverts all 4 rows at once.
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 2).unwrap(), "PED-10");
    assert_eq!(d.cell(1, 2).unwrap(), "PED-20");
    assert_eq!(d.status().changes, 0);

    // Filtered regex replacement only touches matching rows and supports capture groups.
    d.query(
        q(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Madrid"}]}]}"#),
        Some(Sort {
            column: 0,
            desc: true,
        }),
    )
    .unwrap();
    let rx = d
        .replace_all(ReplaceRequest {
            find: r"PED-(\d+)".into(),
            replace: "M-$1".into(),
            column: Some(2),
            regex: true,
            filtered_only: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(rx.cells, 3);
    assert_eq!(d.cell(0, 2).unwrap(), "M-10");
    assert_eq!(d.cell(1, 2).unwrap(), "PED-20"); // Vigo untouched
    assert_eq!(d.cell(2, 2).unwrap(), "M-30");
    assert_eq!(d.cell(3, 2).unwrap(), "M-40");

    // Undo reverts all 3 Madrid rows atomically.
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 2).unwrap(), "PED-10");
    assert_eq!(d.cell(2, 2).unwrap(), "PED-30");
    assert_eq!(d.cell(3, 2).unwrap(), "PED-40");

    // Reverting a cell back to its original value via replace clears its change marker.
    d.edit(0, 2, "TEMP".into()).unwrap();
    assert_eq!(d.status().changes, 1);
    d.replace_all(ReplaceRequest {
        find: "TEMP".into(),
        replace: "PED-10".into(),
        column: Some(2),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(d.status().changes, 0);
}

#[test]
fn group_by_aggregates_numeric_empty_and_filtered() {
    use folio_csv::engine::GroupRequest;
    let (_f, d) = open(
        b"Ciudad;Importe;Nota\nMadrid;10,5;a\nVigo;20;b\nMadrid;30,5;c\n;5;d\nMadrid;N/A;e\nVigo;40;f\n",
        Format::default(),
    );
    let all = d
        .group_by(GroupRequest {
            column: 0,
            value_column: Some(1),
            filtered_only: false,
        })
        .unwrap();
    assert!(!all.capped);
    assert!(!all.filtered);
    assert_eq!(all.total, 6);
    assert_eq!(all.groups.len(), 3);
    assert_eq!(all.groups[0].value, "Madrid");
    assert_eq!(all.groups[0].count, 3);
    assert_eq!(all.groups[0].numeric_count, 2);
    assert!((all.groups[0].sum.unwrap() - 41.0).abs() < 1e-9);
    assert!((all.groups[0].avg.unwrap() - 20.5).abs() < 1e-9);
    assert!((all.groups[0].min.unwrap() - 10.5).abs() < 1e-9);
    assert!((all.groups[0].max.unwrap() - 30.5).abs() < 1e-9);
    assert_eq!(all.groups[1].value, "Vigo");
    assert_eq!(all.groups[1].count, 2);
    assert!((all.groups[1].sum.unwrap() - 60.0).abs() < 1e-9);
    assert_eq!(all.groups[2].value, "");
    assert_eq!(all.groups[2].count, 1);

    // Filtered group-by respects active filter.
    d.query(
        q(r#"{"groups":[{"rules":[{"column":0,"op":"eq","value":"Madrid"}]}]}"#),
        None,
    )
    .unwrap();
    let filtered = d
        .group_by(GroupRequest {
            column: 0,
            value_column: Some(1),
            filtered_only: true,
        })
        .unwrap();
    assert!(filtered.filtered);
    assert_eq!(filtered.total, 3);
    assert_eq!(filtered.groups.len(), 1);
    assert_eq!(filtered.groups[0].value, "Madrid");
    assert_eq!(filtered.groups[0].count, 3);

    // Count-only group-by without numeric column.
    let count_only = d
        .group_by(GroupRequest {
            column: 0,
            value_column: None,
            filtered_only: false,
        })
        .unwrap();
    assert_eq!(count_only.total, 6);
    assert!(count_only.groups[0].sum.is_none());
}

#[test]
fn duplicates_preview_filter_remove_and_undo_preserves_order() {
    use folio_csv::engine::{DuplicateRequest, Structure};
    // Inverted metadata: older/first rows carry different tags to prove we preserve the FIRST occurrence.
    let (_f, d) = open(
        b"Clave;Tag;Orden\nA;primero;1\na;segundo;2\nB;unico;3\nA;tercero;4\nC;c1;5\nC;c2;6\n",
        Format::default(),
    );
    // Insert a virtual row that duplicates key "B" at the end.
    d.structure(Structure::AddRow {
        at: 6,
        values: vec!["b".into(), "virtual".into(), "7".into()],
    })
    .unwrap();
    assert_eq!(d.status().total, 7);

    // Case-insensitive preview finds 3 duplicate groups: A/a/A (3 rows), B/b (2 rows), C/C (2 rows).
    let prev = d
        .duplicates(DuplicateRequest {
            columns: vec![0],
            case_sensitive: false,
            filtered_only: false,
            mode: "preview".into(),
        })
        .unwrap();
    assert!(!prev.capped);
    assert_eq!(prev.total_rows, 7);
    assert_eq!(prev.duplicate_groups, 3);
    assert_eq!(prev.duplicate_rows, 7);
    assert_eq!(prev.redundant_rows, 4);

    // Case-sensitive preview excludes "a" and virtual "b".
    let prev_cs = d
        .duplicates(DuplicateRequest {
            columns: vec![0],
            case_sensitive: true,
            filtered_only: false,
            mode: "preview".into(),
        })
        .unwrap();
    assert_eq!(prev_cs.duplicate_groups, 2); // A (2 rows) and C (2 rows)
    assert_eq!(prev_cs.redundant_rows, 2);

    // Filter mode isolates duplicate rows in original order.
    let flt = d
        .duplicates(DuplicateRequest {
            columns: vec![0],
            case_sensitive: true,
            filtered_only: false,
            mode: "filter".into(),
        })
        .unwrap();
    assert_eq!(flt.status.unwrap().count, 4);
    let flt_rows = d.page(0, 10, 0, 3).unwrap();
    let flt_tags: Vec<&str> = flt_rows.iter().map(|r| r.cells[1].as_str()).collect();
    assert_eq!(flt_tags, vec!["primero", "tercero", "c1", "c2"]);

    // Atomic remove over all rows (case-insensitive) keeps strictly the FIRST occurrence of each key.
    let rem = d
        .duplicates(DuplicateRequest {
            columns: vec![0],
            case_sensitive: false,
            filtered_only: false,
            mode: "remove".into(),
        })
        .unwrap();
    assert_eq!(rem.redundant_rows, 4);
    let st = rem.status.unwrap();
    assert_eq!(st.total, 3);
    assert_eq!(st.count, 3);
    assert_eq!(d.cell(0, 1).unwrap(), "primero");
    assert_eq!(d.cell(1, 1).unwrap(), "unico");
    assert_eq!(d.cell(2, 1).unwrap(), "c1");

    // Single Undo restores all 7 rows (including the virtual row) in exact original logical order!
    d.history(false).unwrap();
    assert_eq!(d.status().total, 7);
    assert_eq!(d.cell(0, 1).unwrap(), "primero");
    assert_eq!(d.cell(1, 1).unwrap(), "segundo");
    assert_eq!(d.cell(2, 1).unwrap(), "unico");
    assert_eq!(d.cell(3, 1).unwrap(), "tercero");
    assert_eq!(d.cell(4, 1).unwrap(), "c1");
    assert_eq!(d.cell(5, 1).unwrap(), "c2");
    assert_eq!(d.cell(6, 1).unwrap(), "virtual");

    // Redo re-applies the atomic removal cleanly.
    d.history(true).unwrap();
    assert_eq!(d.status().total, 3);
    assert_eq!(d.cell(0, 1).unwrap(), "primero");
    assert_eq!(d.cell(1, 1).unwrap(), "unico");
    assert_eq!(d.cell(2, 1).unwrap(), "c1");

    // Composite key collision check: ("a","bc") != ("ab","c").
    let (_f2, d2) = open(b"K1;K2\na;bc\nab;c\n", Format::default());
    let no_dup = d2
        .duplicates(DuplicateRequest {
            columns: vec![0, 1],
            case_sensitive: true,
            filtered_only: false,
            mode: "preview".into(),
        })
        .unwrap();
    assert_eq!(no_dup.duplicate_groups, 0);
    assert_eq!(no_dup.redundant_rows, 0);
}

#[test]
fn transform_column_single_pass_decimal_and_undo() {
    use folio_csv::engine::TransformRequest;
    let (_f, d) = open(
        "Texto;Monto\n  hola   MUNDO árbol ; 12,50 \n  café\t\tcon leche;1.234,56\n;Hola, mundo\nYA;45.25\n".as_bytes(),
        Format::default(),
    );
    // Dry run does not mutate anything.
    let dry = d
        .transform_column(TransformRequest {
            column: 0,
            op: "trim".into(),
            filtered_only: false,
            dry_run: true,
        })
        .unwrap();
    assert_eq!(dry.cells, 2);
    assert_eq!(d.status().changes, 0);

    // collapse_spaces + title with Unicode accents in single pass.
    d.transform_column(TransformRequest {
        column: 0,
        op: "collapse_spaces".into(),
        filtered_only: false,
        dry_run: false,
    })
    .unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "hola MUNDO árbol");
    assert_eq!(d.cell(1, 0).unwrap(), "café con leche");

    d.transform_column(TransformRequest {
        column: 0,
        op: "title".into(),
        filtered_only: false,
        dry_run: false,
    })
    .unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "Hola Mundo Árbol");
    assert_eq!(d.cell(1, 0).unwrap(), "Café Con Leche");
    assert_eq!(d.cell(3, 0).unwrap(), "Ya");

    // Decimal comma_to_dot only modifies pure comma decimals; leaves mixed & text intact.
    let dec = d
        .transform_column(TransformRequest {
            column: 1,
            op: "comma_to_dot".into(),
            filtered_only: false,
            dry_run: false,
        })
        .unwrap();
    assert_eq!(dec.cells, 1);
    assert_eq!(d.cell(0, 1).unwrap(), "12.50");
    assert_eq!(d.cell(1, 1).unwrap(), "1.234,56");
    assert_eq!(d.cell(2, 1).unwrap(), "Hola, mundo");
    assert_eq!(d.cell(3, 1).unwrap(), "45.25");

    // Dot to comma modifies both pure dot decimals.
    let rev = d
        .transform_column(TransformRequest {
            column: 1,
            op: "dot_to_comma".into(),
            filtered_only: false,
            dry_run: false,
        })
        .unwrap();
    assert_eq!(rev.cells, 2);
    assert_eq!(d.cell(0, 1).unwrap(), "12,50");
    assert_eq!(d.cell(3, 1).unwrap(), "45,25");
    assert_eq!(d.cell(1, 1).unwrap(), "1.234,56");

    // Undo reverts dot_to_comma in one step.
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 1).unwrap(), "12.50");
    assert_eq!(d.cell(3, 1).unwrap(), "45.25");

    // Reverting a single edited cell back to its original raw disk value clears change marker.
    let (_f2, d2) = open(b"Val\nhola\n", Format::default());
    d2.transform_column(TransformRequest {
        column: 0,
        op: "upper".into(),
        filtered_only: false,
        dry_run: false,
    })
    .unwrap();
    assert_eq!(d2.status().changes, 1);
    d2.transform_column(TransformRequest {
        column: 0,
        op: "lower".into(),
        filtered_only: false,
        dry_run: false,
    })
    .unwrap();
    assert_eq!(d2.status().changes, 0);
}

#[test]
fn diff_by_position_and_key_handles_duplicates_schema_diff_and_case() {
    use folio_csv::engine::DiffRequest;
    // Both files have duplicate key "K1" with distinct metadata to verify (key, occurrence) pairing.
    let (_fa, a) = open(
        b"Clave;Valor;SoloA\nK1;uno;a1\nK1;dos;a2\nK2;igual;a3\nK3;solo_en_a;a4\n",
        Format::default(),
    );
    let (_fb, b) = open(
        b"Clave;Valor;SoloB\nK1;uno;b1\nK1;DOS_MOD;b2\nK2;igual;b3\nK4;nuevo;b4\n",
        Format::default(),
    );

    // By position: rows 0 & 2 unchanged, rows 1 & 3 modified.
    let by_pos = a
        .diff(
            &b,
            DiffRequest {
                key_column: None,
                case_sensitive: true,
            },
        )
        .unwrap();
    assert_eq!(by_pos.common_columns, vec!["Clave", "Valor"]);
    assert_eq!(by_pos.only_in_a, vec!["SoloA"]);
    assert_eq!(by_pos.only_in_b, vec!["SoloB"]);
    assert_eq!(by_pos.unchanged, 2);
    assert_eq!(by_pos.modified, 2);
    assert_eq!(by_pos.added, 0);
    assert_eq!(by_pos.removed, 0);
    assert!(!by_pos.key_capped);
    assert!(!by_pos.samples_capped);

    // By key (case-sensitive): K1#1 unchanged, K1#2 modified, K2 unchanged, K3 removed, K4 added.
    let by_key = a
        .diff(
            &b,
            DiffRequest {
                key_column: Some("Clave".into()),
                case_sensitive: true,
            },
        )
        .unwrap();
    assert_eq!(by_key.unchanged, 2);
    assert_eq!(by_key.modified, 1);
    assert_eq!(by_key.added, 1);
    assert_eq!(by_key.removed, 1);
    let mod_row = by_key.samples.iter().find(|s| s.kind == "modified").unwrap();
    assert_eq!(mod_row.key, "K1 (#2)");
    assert_eq!(mod_row.changes[0].before, "dos");
    assert_eq!(mod_row.changes[0].after, "DOS_MOD");

    // Case-insensitive key diff treats "k1" == "K1" and "Igual" == "igual".
    let (_fc, c) = open(b"clave;valor\nk1;UNO\nk1;dos\nk2;IGUAL\n", Format::default());
    let ci = a
        .diff(
            &c,
            DiffRequest {
                key_column: Some("Clave".into()),
                case_sensitive: false,
            },
        )
        .unwrap();
    assert_eq!(ci.unchanged, 3);
    assert_eq!(ci.modified, 0);
    assert_eq!(ci.removed, 1); // K3

    // Missing key column returns a clear Spanish error.
    let err = a
        .diff(
            &b,
            DiffRequest {
                key_column: Some("SoloA".into()),
                case_sensitive: true,
            },
        )
        .unwrap_err();
    assert!(err.contains("columna clave"), "{err}");
}

#[test]
fn duplicate_selection_preserves_sort_without_poisoning_refinements() {
    use folio_csv::engine::DuplicateRequest;
    let (_f, d) = open(
        b"key,value\nA,rojo\nA,rojo2\nB,rojounico\nC,azul\n",
        Format::default(),
    );
    let search = |s: &str| Query {
        search: s.into(),
        ..Default::default()
    };
    let sort = Some(Sort {
        column: 1,
        desc: true,
    });
    d.query(search("rojo"), sort.clone()).unwrap();
    let filter = || {
        d.duplicates(DuplicateRequest {
            columns: vec![0],
            filtered_only: true,
            mode: "filter".into(),
            ..Default::default()
        })
        .unwrap()
    };
    filter();
    assert!(d.status().duplicates_only);
    assert_eq!(
        d.page(0, 3, 0, 2)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [1, 0]
    );
    assert_eq!(d.stats(0).unwrap().total, 2);
    assert_eq!(d.query(search("rojounico"), sort.clone()).unwrap().count, 1);
    assert!(!d.status().duplicates_only);
    assert_eq!(d.query(Query::default(), None).unwrap().count, 4);
    assert_eq!(d.query(search("rojounico"), sort.clone()).unwrap().count, 1);
    d.query(search("rojo"), sort).unwrap();
    filter();
    let status = d.edit(1, 1, "azul".into()).unwrap();
    assert!(!status.duplicates_only);
    assert_eq!(status.count, 2);
}

#[test]
fn bulk_changes_after_column_removal_match_preview_and_history() {
    use folio_csv::engine::{ReplaceRequest, Structure, TransformRequest};
    let (_f, d) = open(
        b"id,city,upper\n1,madrid,MADRID\n2,sevilla,otro\n",
        Format::default(),
    );
    d.structure(Structure::RemoveColumn { at: 0 }).unwrap();
    let transform = |dry_run| {
        d.transform_column(TransformRequest {
            column: 0,
            op: "upper".into(),
            dry_run,
            ..Default::default()
        })
        .unwrap()
        .cells
    };
    assert_eq!(transform(true), 2);
    assert_eq!(transform(false), 2);
    assert_eq!(d.row_values(0).unwrap(), ["MADRID", "MADRID"]);
    d.history(false).unwrap();
    assert_eq!(d.row_values(0).unwrap(), ["madrid", "MADRID"]);
    let replace = |dry_run| {
        d.replace_all(ReplaceRequest {
            column: Some(0),
            find: "madrid".into(),
            replace: "MADRID".into(),
            dry_run,
            ..Default::default()
        })
        .unwrap()
        .cells
    };
    assert_eq!(replace(true), 1);
    assert_eq!(replace(false), 1);
    d.history(false).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "madrid");
    d.history(true).unwrap();
    assert_eq!(d.cell(0, 0).unwrap(), "MADRID");
    // A shifted physical index outside the logical row must not swallow a clear.
    let clear = d
        .replace_all(ReplaceRequest {
            column: Some(1),
            find: "otro".into(),
            replace: String::new(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(clear.cells, 1);
    assert_eq!(d.cell(1, 1).unwrap(), "");
}

#[test]
fn batch_replacement_preserves_numeric_order_on_edit_undo_redo_and_export() {
    use folio_csv::engine::ReplaceRequest;
    let (_f, d) = open(b"n\n1\n11\n12\n21\n", Format::default());
    d.query(
        Query::default(),
        Some(Sort {
            column: 0,
            desc: false,
        }),
    )
    .unwrap();
    let values = || {
        d.page(0, 8, 0, 1)
            .unwrap()
            .into_iter()
            .map(|r| r.cells[0].clone())
            .collect::<Vec<_>>()
    };
    d.replace_all(ReplaceRequest {
        find: "^1".into(),
        replace: "9".into(),
        regex: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(values(), ["9", "21", "91", "92"]);
    d.history(false).unwrap();
    assert_eq!(values(), ["1", "11", "12", "21"]);
    d.history(true).unwrap();
    assert_eq!(values(), ["9", "21", "91", "92"]);
    let out = NamedTempFile::new().unwrap().into_temp_path();
    d.save(&out, true).unwrap();
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "n\n9\n21\n91\n92\n"
    );
}

#[test]
fn group_limit_never_underreports_retained_keys() {
    use folio_csv::engine::GroupRequest;
    let mut input = String::from("key,n\n");
    input.push_str(&"FOCO,1\n".repeat(65_536));
    for n in 0..50_000 {
        input.push_str(&format!("{n},1\n"));
    }
    input.push_str(&"FOCO,1\n".repeat(15_536));
    let (_f, d) = open(input.as_bytes(), Format::default());
    let result = d
        .group_by(GroupRequest {
            value_column: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert!(result.capped);
    assert_eq!(result.groups.len(), 50_000);
    for group in result.groups {
        let expected = if group.value == "FOCO" { 81_072 } else { 1 };
        assert_eq!(group.count, expected);
        assert_eq!(group.sum, Some(expected as f64));
    }
}

#[test]
fn diff_checks_limit_before_matching_and_pairs_repeated_headers_by_position() {
    use folio_csv::engine::DiffRequest;
    let (_fa, a) = open(b"id,id\n1,2\n", Format::default());
    let (_fb, b) = open(b"id,id\n1,3\n", Format::default());
    let diff = a.diff(&b, DiffRequest::default()).unwrap();
    assert_eq!(diff.modified, 1);
    assert!(diff.only_in_a.is_empty() && diff.only_in_b.is_empty());
    assert_eq!(diff.samples[0].changes[0].before, "2");
    let file = "id\n".to_owned() + &"x\n".repeat(200_001);
    let (_fc, c) = open(file.as_bytes(), Format::default());
    let by_key = DiffRequest {
        key_column: Some("id".into()),
        ..Default::default()
    };
    assert!(c.diff(&c, by_key).unwrap_err().contains("200.000"));
    let diff = c.diff(&c, DiffRequest::default()).unwrap();
    assert_eq!((diff.unchanged, diff.added, diff.removed), (200_001, 0, 0));
}

#[test]
fn range_values_respects_view_revision_columns_and_cell_limit() {
    let long = "ñ".repeat(3000);
    let mut input = format!("id,note\n1,{long}\n");
    for i in 2..=5001 {
        input.push_str(&format!("{i},nota\n"));
    }
    let (_f, d) = open(input.as_bytes(), Format::default());
    let rev = d.status().revision;
    assert_eq!(
        d.range_values(0, 1000, &[1, 0], rev).unwrap()[0],
        [long, "1".into()]
    );
    assert!(d.range_values(0, 5001, &[0], rev).is_err());
    assert!(d.range_values(5000, 2, &[0], rev).is_err());
    assert!(d.range_values(0, 1, &[2], rev).is_err());
    let sorted = d
        .query(
            Query::default(),
            Some(Sort {
                column: 0,
                desc: true,
            }),
        )
        .unwrap();
    assert!(d.range_values(0, 1, &[0], rev).is_err());
    let rows = d.range_values(0, 5000, &[0], sorted.revision).unwrap();
    assert_eq!(rows[0], ["5001"]);
    assert_eq!(rows[4999], ["2"]);
}

#[test]
fn exact_group_filter_and_tsv_export_keep_case_tabs_and_newlines() {
    use folio_csv::engine::SaveOptions;
    let (_f, d) = open(
        b"key,note\nALFA,\"a\tb\nc\"\nalfa,y\n",
        Format {
            separator: Some(",".into()),
            ..Default::default()
        },
    );
    let status = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"exact","value":"ALFA"}]}]}"#),
            None,
        )
        .unwrap();
    assert_eq!(status.count, 1);
    let out = NamedTempFile::new().unwrap().into_temp_path();
    d.save_with(
        &out,
        SaveOptions {
            format: Some("tsv".into()),
            filtered: true,
            bom: true,
            columns: Some(vec![1, 0]),
        },
    )
    .unwrap();
    assert_eq!(
        std::fs::read(&out).unwrap(),
        b"\xef\xbb\xbfnote\tkey\n\"a\tb\nc\"\tALFA\n"
    );
}

#[test]
fn integrity_sorted_duplicates_remove_first_logical_row_and_restore_history() {
    use folio_csv::engine::DuplicateRequest;
    let (_f, d) = open(b"key,value\nA,1\nA,2\nB,3\n", Format::default());
    d.query(
        Query::default(),
        Some(Sort {
            column: 1,
            desc: true,
        }),
    )
    .unwrap();
    let values = || {
        d.page(0, 10, 0, 2)
            .unwrap()
            .into_iter()
            .map(|r| r.cells[1].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(values(), ["3", "2", "1"]);
    d.duplicates(DuplicateRequest {
        columns: vec![0],
        filtered_only: true,
        mode: "remove".into(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(values(), ["3", "2"]);
    d.history(false).unwrap();
    assert_eq!(values(), ["3", "2", "1"]);
    d.history(true).unwrap();
    assert_eq!(values(), ["3", "2"]);
}

#[test]
fn integrity_batch_filter_across_inserted_spans_and_history() {
    use folio_csv::engine::{Recipe, RecipeStep, Structure};
    let (_f, d) = open(b"name,Total\nLuis,0\nAna,20\nMarta,21\n", Format::default());
    let filter = |limit: &str| Recipe {
        steps: vec![RecipeStep::FilterKeep {
            column: "Total".into(),
            op: "gt".into(),
            value: limit.into(),
            value2: String::new(),
            case_sensitive: false,
        }],
        ..Default::default()
    };
    let names = || {
        (0..d.status().total)
            .map(|i| d.cell(i, 0).unwrap())
            .collect::<Vec<_>>()
    };
    d.run_recipe(filter("0")).unwrap();
    assert_eq!(names(), ["Ana", "Marta"]);
    d.history(false).unwrap();
    assert_eq!(names(), ["Luis", "Ana", "Marta"]);
    d.history(true).unwrap();
    d.structure(Structure::AddRow {
        at: 1,
        values: vec!["Extra".into(), "0".into()],
    })
    .unwrap();
    d.run_recipe(filter("0")).unwrap();
    assert_eq!(names(), ["Ana", "Marta"]);
    d.history(false).unwrap();
    assert_eq!(names(), ["Ana", "Extra", "Marta"]);
    d.history(true).unwrap();
    assert_eq!(names(), ["Ana", "Marta"]);
    d.run_recipe(filter("30")).unwrap();
    assert!(names().is_empty());
    d.history(false).unwrap();
    assert_eq!(names(), ["Ana", "Marta"]);
    d.history(true).unwrap();
    assert!(names().is_empty());
}

#[test]
fn accuracy_group_overflow_never_returns_nonfinite_totals() {
    let (_f, d) = open(b"key,n\nx,1e308\nx,1e308\n", Format::default());
    let result = d
        .group_by(folio_csv::engine::GroupRequest {
            column: 0,
            value_column: Some(1),
            filtered_only: false,
        })
        .unwrap();
    let group = &result.groups[0];
    assert_eq!(group.numeric_count, 2);
    assert_eq!(group.sum, None);
    // The total overflows but its average is representable.
    assert_eq!(group.avg, Some(1e308));
    assert_eq!(group.max, Some(1e308));
}

#[test]
fn accuracy_capped_previews_count_only_reported_cells() {
    use folio_csv::engine::{FormulaRequest, ReplaceRequest, TransformRequest};
    let csv = "v\n".to_owned() + &"xx\n".repeat(200_001);
    let (_f, d) = open(csv.as_bytes(), Format::default());
    let replace = d
        .replace_all(ReplaceRequest {
            find: "x".into(),
            replace: "y".into(),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert!(replace.capped);
    assert_eq!(
        (replace.rows, replace.cells, replace.matches),
        (200_000, 200_000, 400_000)
    );
    let transform = d
        .transform_column(TransformRequest {
            op: "upper".into(),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert!(transform.capped);
    assert_eq!((transform.rows, transform.cells), (200_000, 200_000));
    let formula = d
        .apply_formula(FormulaRequest {
            expression: "1".into(),
            new_column_name: Some("n".into()),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert!(formula.capped);
    assert_eq!(
        (formula.affected_rows, formula.cells_changed),
        (200_000, 200_000)
    );
    assert!(!d.status().undo);
}

#[test]
fn grouped_decimal_totals_keep_cents_and_micro_units() {
    use folio_csv::engine::GroupRequest;
    let (_file, doc) = open(
        b"Ciudad;Importe\nMadrid;0,10\nMadrid;0,20\nVigo;-0,10\nVigo;0,100001\n",
        Format::default(),
    );
    let stats = doc.stats(1).unwrap();
    assert_eq!(stats.sum, Some(0.300001));
    assert_eq!(stats.avg, Some(0.07500025));
    let result = doc
        .group_by(GroupRequest {
            column: 0,
            value_column: Some(1),
            filtered_only: false,
        })
        .unwrap();
    let group = |city: &str| result.groups.iter().find(|row| row.value == city).unwrap();
    assert_eq!(group("Madrid").sum, Some(0.3));
    assert_eq!(group("Madrid").avg, Some(0.15));
    assert_eq!(group("Vigo").sum, Some(0.000001));
}

#[test]
fn compensated_large_sum_grouped_commas_and_fractional_cancellation() {
    let (_file, d) = open(b"id,n\n1,1e308\n2,1e308\n3,-1e308\n", Format::default());
    assert_eq!(d.stats(1).unwrap().sum, Some(1e308));
    let s = format!(
        "id,n\n{}x,0.000001\ny,-20000000000\n",
        "a,1000000000\n".repeat(20)
    );
    let (_file, d) = open(s.as_bytes(), Format::default());
    assert_eq!(d.stats(1).unwrap().sum, Some(1e-6));
    let (_file, d) = open(
        b"id,n\n1,999\n2,\"1,000\"\n3,\"1,000,000\"\n4,2\n",
        Format::default(),
    );
    assert_eq!(d.stats(1).unwrap().sum, Some(1002001.0));
    let (_file, d) = open(b"id,n\n1,\"1,234\"\n2,\"1,5\"\n", Format::default());
    assert_eq!(d.stats(1).unwrap().sum, Some(2.734));
}

#[test]
fn sort_grouping_dates_blanks_and_filter_long_integers() {
    let (_f, d) = open(
        b"id,n\n1,999\n2,\"1,000\"\n3,\"1,000,000\"\n4,2\n5,\n",
        Format::default(),
    );
    d.query(
        Query::default(),
        Some(Sort {
            column: 1,
            desc: true,
        }),
    )
    .unwrap();
    assert_eq!(
        d.page(0, 5, 0, 2)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [2, 1, 0, 3, 4]
    );
    let (_f,d)=open(b"id,t\n9007199254740992,2024-03-01T00:00:00Z\n9007199254740993,2024-03-01T00:30:00+02:00\n",Format::default());
    d.query(
        Query::default(),
        Some(Sort {
            column: 1,
            desc: false,
        }),
    )
    .unwrap();
    assert_eq!(d.page(0, 2, 0, 2).unwrap()[0].id, 1);
    let st = d
        .query(
            q(r#"{"groups":[{"rules":[{"column":0,"op":"gt","value":"9007199254740992"}]}]}"#),
            None,
        )
        .unwrap();
    assert_eq!(st.count, 1);
}

#[test]
fn save_while_reading_stats_preserves_every_row() {
    let data = "id,value\n".to_string() + &"1,sample\n".repeat(150000);
    let (_file, d) = open(data.as_bytes(), Format::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("saved.csv");
    std::thread::scope(|s| {
        let handle = s.spawn(|| d.save(&dest, false));
        while !handle.is_finished() && std::fs::read_dir(dir.path()).unwrap().next().is_none() {
            std::thread::yield_now();
        }
        d.stats(0).unwrap();
        handle.join().unwrap().unwrap();
    });
    assert_eq!(std::fs::read_to_string(dest).unwrap(), data);
}

#[test]
fn grouping_uses_late_evidence_even_outside_the_view() {
    for padding in [1, 1800] {
        let data = format!("id,n,pad\n{}2,999,y\n3,\"1,000,000\",z\n",
            format!("1,\"1,000\",{}\n", "x".repeat(padding)).repeat(2500));
        let (_file, d) = open(data.as_bytes(), Format::default());
        assert_eq!(d.stats(1).unwrap().sum, Some(3500999.0));
        d.query(q(r#"{"groups":[{"rules":[{"column":0,"op":"lt","value":"3"}]}]}"#),
            Some(Sort { column: 1, desc: false })).unwrap();
        assert_eq!(d.page(0, 1, 0, 2).unwrap()[0].id, 2500);
        assert_eq!(d.stats(1).unwrap().sum, Some(2500999.0));
    }
}

#[test]
fn cancellation_across_scaled_sums() {
    let (_file, d) = open(b"x\n1e280\n1e280\n1e260\n-2e280\n", Format::default());
    assert_eq!(d.stats(0).unwrap().sum, Some(1e260));
}

#[test]
fn sequential_scan_rejects_nul_after_preview() {
    let mut f = NamedTempFile::new().unwrap();
    write!(f, "id,v\n{}2,bad\0value\n", "1,abcdefghijklmnopqrstuvwxyz0123456789\n".repeat(5000)).unwrap();
    let doc = Document::open(Some(f.path().to_owned()), Format::default()).unwrap();
    for _ in 0..500 {
        let status = doc.status();
        if let Some(error) = status.error {
            assert!(error.contains("binario") || error.contains("nulos"));
            return;
        }
        assert!(!status.ready);
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("index timeout");
}
