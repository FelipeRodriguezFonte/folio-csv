use folio_csv::{
    engine::{DiffRequest, Document, Format, DIFF_PAGE_SIZE},
    workspace::{Action, Workspace},
};
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

fn fixture(text: &str) -> (NamedTempFile, Arc<Document>) {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(text.as_bytes()).unwrap();
    let doc = Document::open(
        Some(f.path().to_owned()),
        Format {
            separator: Some(",".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !doc.status().ready {
        assert!(Instant::now() < deadline && doc.status().error.is_none());
        std::thread::sleep(Duration::from_millis(5));
    }
    (f, doc)
}

fn keyed() -> DiffRequest {
    DiffRequest {
        key_column: Some("id".into()),
        case_sensitive: false,
    }
}

#[test]
fn disk_key_join_passes_200k_and_keeps_duplicate_order_across_runs() {
    // All values are unique except the first and last key, separated by
    // multiple sort runs. The other file puts distinct keys in reverse order.
    use std::fmt::Write as _;
    let mut left = String::from("id,txt\ndup,one\n");
    let mut right = String::from("txt,ID\nONE,DUP\n");
    for i in 0..200_001 {
        writeln!(left, "{i},x{i}").unwrap();
        let k = 200_000 - i;
        writeln!(right, "x{k},{k}").unwrap();
    }
    left.push_str("dup,two\nremoved,old\n");
    right.push_str("changed,dup\nnew,added\n");
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let report = a.diff_offline(&b, keyed()).unwrap();
    let s = &report.summary;
    assert_eq!(
        (
            s.rows_a,
            s.rows_b,
            s.unchanged,
            s.modified,
            s.added,
            s.removed
        ),
        (200_004, 200_004, 200_002, 1, 1, 1)
    );
    let rows = report.page("modified", 0).unwrap();
    assert_eq!(rows[0].key, "dup (#2)");
    assert_eq!(rows[0].changes[0].before, "two");
    assert_eq!(rows[0].changes[0].after, "changed");
    assert_eq!(report.page("added", 0).unwrap()[0].key, "added");
    assert_eq!(report.page("removed", 0).unwrap()[0].key, "removed");
}

#[test]
fn pages_reach_late_differences_in_every_filter_and_keep_unsaved_edits() {
    let (_fa, a) = fixture(&("id,value\n".to_owned() + &"1,same\n".repeat(811)));
    let (_fb, b) = fixture(&("id,value\n".to_owned() + &"1,new\n".repeat(811) + "2,extra\n"));
    b.edit(810, 1, "last".into()).unwrap();
    for req in [DiffRequest::default(), keyed()] {
        let report = a.diff_offline(&b, req).unwrap();
        assert_eq!((report.summary.modified, report.summary.added), (811, 1));
        assert_eq!(
            report.page("all", 0).unwrap().len(),
            DIFF_PAGE_SIZE as usize
        );
        assert_eq!(report.page("all", 800).unwrap().len(), 12);
        let last = report.page("modified", 800).unwrap();
        assert_eq!(last.len(), 11);
        assert_eq!(last[10].changes[0].after, "last");
        assert_eq!(report.page("added", 0).unwrap().len(), 1);
        assert!(report.page("added", 1).unwrap().is_empty());
        assert!(report.page("all", u64::MAX).unwrap().is_empty());
        assert!(report.page("unknown", 0).is_err());
    }
}

#[test]
fn disk_and_fast_match_reordered_columns_case_empty_keys_and_quoted_values() {
    let (_fa, a) = fixture(
        "id,v,v,left\nÄ,first,\"a\nb\",1\n,empty,unchanged,2\nÄ,last,\"x,y\",3\nZ,only,,4\n",
    );
    let (_fb, b) = fixture(
        "v,v,ID,right\nempty,unchanged,,22\nfirst,\"a\nb\",ä,11\nlast,\"x\ty\",Ä,33\nonly,,Y,44\n",
    );
    for case_sensitive in [true, false] {
        for key_column in [None, Some("v".into()), Some("id".into())] {
            let req = DiffRequest {
                case_sensitive,
                key_column,
            };
            let fast = a.diff(&b, req.clone()).unwrap();
            let disk = a.diff_offline(&b, req).unwrap();
            let s = &disk.summary;
            assert_eq!(s.only_in_a, fast.only_in_a);
            assert_eq!(s.only_in_b, fast.only_in_b);
            assert_eq!(
                (s.added, s.removed, s.modified, s.unchanged),
                (fast.added, fast.removed, fast.modified, fast.unchanged)
            );
            let canonical = |rows: Vec<folio_csv::engine::DiffRow>| {
                let mut values: Vec<_> = rows
                    .iter()
                    .map(|r| serde_json::to_string(r).unwrap())
                    .collect();
                values.sort();
                values
            };
            assert_eq!(
                canonical(disk.page("all", 0).unwrap()),
                canonical(fast.samples)
            );
        }
    }
}

#[test]
fn workspace_exports_all_tsv_cells_protects_sources_and_releases_reports() {
    let ws = Workspace::default();
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let value = ws
            .dispatch(Action::Open {
                path: Some(path),
                format: Format::default(),
                replace: None,
            })
            .unwrap();
        let id = value["id"].as_u64().unwrap() as u32;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let st = ws.dispatch(Action::Status { id }).unwrap();
            if st["ready"].as_bool().unwrap() {
                assert!(st["error"].is_null(), "error: {}", st["error"]);
                return id;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let left = open("left.csv", "Valor,Valor,Pedido\n10,20,P1\n30,40,P2\n");
    let right = open("right.csv", "Valor,Valor,Pedido\n10,20,P1\n30,99,P2\n");
    let duplicate = ws
        .dispatch(Action::DiffOffline {
            id: left,
            other: right,
            options: DiffRequest::default(),
        })
        .unwrap();
    let duplicate_id = duplicate["report"].as_u64().unwrap() as u32;
    let csv = dir.path().join("duplicates.csv");
    let tsv = dir.path().join("duplicates.tsv");
    ws.export_diff_csv(duplicate_id, "all", &csv).unwrap();
    ws.export_diff(duplicate_id, "all", &tsv).unwrap();
    for (path, separator) in [(csv, b','), (tsv, b'\t')] {
        let mut reader = csv::ReaderBuilder::new().delimiter(separator).from_path(path).unwrap();
        let record = reader.records().next().unwrap().unwrap();
        assert_eq!(&record[2], "Valor (columna 2)");
        assert_eq!(&record[3], "40");
        assert_eq!(&record[4], "99");
    }
    ws.dispatch(Action::CloseDiff { report: duplicate_id }).unwrap();
    let a = open("a.csv", &("id,x,y\n".to_owned() + &"1,a,b\n".repeat(604)));
    let b = open(
        "b.csv",
        &("id,x,y\n".to_owned() + &"1,c,\"d\te\nf\"\n".repeat(604) + ",,\n"),
    );
    let compare = || {
        let res = ws
            .dispatch(Action::DiffOffline {
                id: a,
                other: b,
                options: DiffRequest::default(),
            })
            .unwrap();
        assert_eq!(res["rows"].as_array().unwrap().len(), 100);
        res["report"].as_u64().unwrap() as u32
    };
    let report = compare();
    let csv_path = dir.path().join("changes.csv");
    assert_eq!(
        ws.export_diff_csv(report, "modified", &csv_path).unwrap(),
        604
    );
    let records = csv::Reader::from_path(csv_path)
        .unwrap()
        .records()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 1208);
    assert_eq!(&records[1207][4], "d\te\nf");
    let out = dir.path().join("changes.tsv");
    assert!(ws
        .export_diff(report, "all", &dir.path().join("a.csv"))
        .is_err());
    assert_eq!(ws.export_diff(report, "all", &out).unwrap(), 605);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .from_path(&out)
        .unwrap();
    let rows: Vec<_> = reader.records().map(|r| r.unwrap()).collect();
    drop(reader);
    assert_eq!(rows.len(), 1209);
    assert_eq!(&rows[1207][4], "d\te\nf");
    assert_eq!(&rows[1208][0], "Añadida");
    assert_eq!(ws.export_diff(report, "added", &out).unwrap(), 1);
    let exported = std::fs::read(&out).unwrap();
    assert!(ws.export_diff(report, "invalid", &out).is_err());
    assert_eq!(std::fs::read(&out).unwrap(), exported);
    let get = |report| {
        ws.dispatch(Action::DiffPage {
            report,
            filter: "modified".into(),
            start: 600,
        })
    };
    assert_eq!(get(report).unwrap().as_array().unwrap().len(), 4);
    ws.dispatch(Action::CloseDiff { report }).unwrap();
    assert!(get(report).is_err());
    let latest = compare();
    ws.dispatch(Action::CloseDiff { report }).unwrap();
    assert!(get(latest).is_ok());
    ws.dispatch(Action::Close { id: b }).unwrap();
    assert!(get(latest).is_err());
}

#[test]
fn cancellation_during_spill_leaves_documents_usable() {
    let (_file, a) = fixture(&("id,x\n".to_owned() + &"K,value\n".repeat(220_000)));
    let worker = a.clone();
    let task = std::thread::spawn(move || worker.diff_offline(&worker, keyed()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while a.status().work == 0 && !task.is_finished() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    a.cancel();
    assert!(matches!(task.join().unwrap(),Err(msg) if msg.contains("cancelada")));
    assert_eq!(a.status().count, 220_000);
    assert_eq!(a.cell(219_999, 1).unwrap(), "value");
}

#[test]
fn advanced_rules_map_columns_normalize_compound_keys_and_apply_tolerances() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa,a)=fixture("id,name,amount,date,ignored\n01,Málaga,100,23/01/2026,X\n01,New York,0.1,10/02/2026,Y\n01,Paris,3.00,10/02/2026,Z\n02,Abc,9007199254740993,10/02/2026,Z\n");
    let (_fb,b)=fixture("city,day,code,price,ignored\nNEWYORK,2026-02-10,01,0.11,no\nMalaga,2026-01-23,01,101,no\nparis,2026-02-10,01,3.10,no\nAbc,2026-02-10,02,9007199254740992,Z\n");
    let rules = DiffRules {
        pairs: Some(vec![[0, 2], [1, 0], [2, 3], [3, 1]]),
        keys: vec![0, 1],
        normalization: Normalization {
            ignore_spaces: true,
            ignore_accents: true,
            formats: true,
        },
        absolute: 0.01,
        percent: 1.0,
    };
    let fast = a
        .diff_with(&b, DiffRequest::default(), rules.clone())
        .unwrap();
    let disk = a
        .diff_offline_with(&b, DiffRequest::default(), rules.clone())
        .unwrap();
    assert_eq!(
        (fast.unchanged, fast.modified, fast.added, fast.removed),
        (2, 2, 0, 0)
    );
    assert_eq!(disk.summary.modified, 2);
    let rows = disk.page("all", 0).unwrap();
    let paris = rows.iter().find(|r| r.row_a == Some(3)).unwrap();
    assert_eq!((paris.row_b, paris.changes.len()), (Some(3), 1));
    assert_eq!(
        (paris.changes[0].column_a, paris.changes[0].column_b),
        (3, 4)
    );
    let mut invalid = rules.clone();
    invalid.keys = vec![4];
    assert!(a.diff_with(&b, DiffRequest::default(), invalid).is_err());
    let mut invalid = rules;
    invalid.pairs = Some(vec![[0, 1], [1, 1]]);
    assert!(a.diff_with(&b, DiffRequest::default(), invalid).is_err());
}

#[test]
fn composite_keys_do_not_collide_or_merge_nearby_identifiers() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("id,key,v\na:b,c,1\na,b:c,2\n001,x,3\n1,x,4\n");
    let (_fb, b) = fixture("id,key,v\na,b:c,2\na:b,c,1\n2,x,3\n1,x,4\n");
    let rules = DiffRules {
        keys: vec![0, 1],
        absolute: 100.,
        ..Default::default()
    };
    let diff = a.diff_with(&b, DiffRequest::default(), rules).unwrap();
    assert_eq!((diff.unchanged, diff.added, diff.removed), (3, 1, 1));
}

#[test]
fn reconciliation_plan_identifies_original_positions_and_raw_cell_values() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let open = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        ws.dispatch(Action::Open {
            path: Some(p),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
            .as_u64()
            .unwrap() as u32
    };
    let a = open("a.csv", "id,txt\n2,wipe\n1,old\n1,second\n");
    let b = open("b.csv", "id,txt\n1,old\n1,\"new\ntext\"\n3,add\n");
    let r = ws
        .dispatch(Action::DiffOffline {
            id: a,
            other: b,
            options: keyed(),
        })
        .unwrap();
    let id = r["report"].as_u64().unwrap() as u32;
    let path = dir.path().join("changes.jsonl");
    assert_eq!(ws.export_patch(id, &path).unwrap(), 3);
    let ops: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(ops[0]["action"], "update");
    assert_eq!(ops[0]["rowA"], 3);
    assert_eq!(ops[0]["rowB"], 2);
    assert_eq!(ops[0]["changes"][0]["after"], "new\ntext");
    assert_eq!(ops[1]["action"], "delete");
    assert_eq!(ops[2]["action"], "insert");
    assert!(ws.export_patch(id, &dir.path().join("a.csv")).is_err());
}

#[test]
fn trailing_decimal_separators_are_not_treated_as_equivalent_and_ignored_columns_are_visible() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa, a) = fixture("id,val,dropme\n1,1.,a\n2,\"1,\",b\n");
    let (_fb, b) = fixture("id,val,dropme\n1,1,a\n2,1,b\n");
    let rules = DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        keys: vec![0],
        normalization: Normalization {
            formats: true,
            ..Default::default()
        },
        absolute: 0.0,
        percent: 0.0,
    };
    let diff = a.diff_with(&b, DiffRequest::default(), rules).unwrap();
    assert_eq!(diff.modified, 2);
    assert_eq!(diff.ignored_columns, vec!["dropme"]);
    assert!(diff.only_in_a.is_empty() && diff.only_in_b.is_empty());

    // Even with a large numeric tolerance, malformed trailing separators must not match.
    let (_fc, c) = fixture("id,val\n1,1.\n");
    let (_fd, d) = fixture("id,val\n1,1\n");
    let tol = DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        keys: vec![0],
        absolute: 10.0,
        ..Default::default()
    };
    assert_eq!(
        c.diff_with(&d, DiffRequest::default(), tol)
            .unwrap()
            .modified,
        1
    );
}

#[cfg(unix)]
#[test]
fn workspace_rejects_symlink_destinations_for_save_export_and_patch() {
    use folio_csv::engine::SaveOptions;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let open = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        ws.dispatch(Action::Open {
            path: Some(p),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
            .as_u64()
            .unwrap() as u32
    };
    let a = open("a.csv", "id,v\n1,old\n");
    let b = open("b.csv", "id,v\n1,new\n");
    let report = ws
        .dispatch(Action::DiffOffline {
            id: a,
            other: b,
            options: keyed(),
        })
        .unwrap()["report"]
        .as_u64()
        .unwrap() as u32;
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, "keep-me").unwrap();
    let link = dir.path().join("link.out");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    assert!(ws.export_diff(report, "all", &link).is_err());
    assert!(ws.export_patch(report, &link).is_err());
    assert!(ws.save(a, &link, SaveOptions::default()).is_err());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");
}

#[test]
fn diff_export_and_patch_refuse_to_overwrite_file_b() {
    let (_fa, a_doc) = fixture("id,v\n1,old\n");
    let (fb, b_doc) = fixture("id,v\n1,new\n");
    let path_a = a_doc.path().unwrap().to_path_buf();
    let path_b = fb.path().to_path_buf();

    // Direct DiffArchive guard (independent of Workspace open-document checks).
    let archive = a_doc.diff_offline(&b_doc, keyed()).unwrap();
    drop(b_doc);
    let err_csv = archive.export_csv(&path_b, "all", &a_doc).unwrap_err();
    assert!(err_csv.contains("original"), "{err_csv}");
    assert_eq!(std::fs::read_to_string(&path_b).unwrap(), "id,v\n1,new\n");

    // Workspace patch export also refuses overwriting file B.
    let ws = Workspace::default();
    let open = |p: &std::path::Path| {
        ws.dispatch(Action::Open {
            path: Some(p.to_path_buf()),
            format: Format::default(),
            replace: None,
        })
        .unwrap()["id"]
            .as_u64()
            .unwrap() as u32
    };
    let a = open(&path_a);
    let b = open(&path_b);
    let report = ws
        .dispatch(Action::DiffOffline {
            id: a,
            other: b,
            options: keyed(),
        })
        .unwrap()["report"]
        .as_u64()
        .unwrap() as u32;
    let err_patch = ws.export_patch(report, &path_b).unwrap_err();
    assert!(
        err_patch.contains("abiertos") || err_patch.contains("original"),
        "{err_patch}"
    );
    assert_eq!(std::fs::read_to_string(&path_b).unwrap(), "id,v\n1,new\n");
}

#[test]
fn accuracy_diff_iso_keys_decimal_tolerance_and_exact_ids() {
    use folio_csv::engine::{DiffRules, Normalization};
    let (_fa, a) = fixture("id,v\n2024-03-01T00:00:00Z,0.30000000000000004\nb,.5\nc,1000000000000000001\nd,001\ne,2024-03-01T01:00:00+01:00\n");
    let (_fb, b) =
        fixture("id,v\n2024-03-01,0.3\nb,0.5\nc,1000000000000000002\nd,1\ne,2024-03-01\n");
    let rules = DiffRules {
        keys: vec![0],
        normalization: Normalization {
            formats: true,
            ..Default::default()
        },
        absolute: 0.001,
        ..Default::default()
    };
    for case_sensitive in [false, true] {
        let req = DiffRequest {
            case_sensitive,
            ..Default::default()
        };
        let fast = a.diff_with(&b, req.clone(), rules.clone()).unwrap();
        let disk = a.diff_offline_with(&b, req, rules.clone()).unwrap();
        for r in [&fast, &disk.summary] {
            assert_eq!((r.unchanged, r.modified, r.added, r.removed), (3, 2, 0, 0));
        }
    }
}

#[test]
fn repeated_edited_keys_offer_verified_identity_in_both_modes() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("Pedido,Cliente,Ciudad\n1,A,M\n2,A,M\n3,B,V\n4,B,V\n");
    let (_fb, b) = fixture("Pedido,Cliente,Ciudad\n1,A,S\n2,A,M\n3,C,V\n4,B,V\n");
    let (_fc, c) = fixture("Pedido,Cliente,Ciudad\n2,A,S\n1,A,M\n3,C,V\n4,B,V\n");
    let (_fd, d) = fixture("Pedido,Cliente,Ciudad\n1,A,M\n1,A,M\n3,B,V\n4,B,V\n");
    let (_fe, e) = fixture("Pedido,Cliente,Ciudad\n1,A,S\n1,A,M\n3,C,V\n4,B,V\n");
    for disk in [false, true] {
        let compare = |left: &Document, right: &Document, keys: Vec<usize>| {
            let rules = DiffRules {
                keys,
                ..Default::default()
            };
            if disk {
                left.diff_offline_with(right, DiffRequest::default(), rules)
                    .unwrap()
                    .summary
                    .clone()
            } else {
                left.diff_with(right, DiffRequest::default(), rules)
                    .unwrap()
            }
        };
        let ambiguous = compare(&a, &b, vec![1, 2]);
        assert!(ambiguous.repeated_key);
        assert_eq!(ambiguous.suggested_key, Some(0));
        let fixed = compare(&a, &b, vec![ambiguous.suggested_key.unwrap()]);
        assert_eq!(
            (fixed.modified, fixed.unchanged, fixed.added, fixed.removed),
            (2, 2, 0, 0)
        );
        assert!(!fixed.repeated_key);
        assert_eq!(compare(&a, &c, vec![1, 2]).suggested_key, None);
        assert_eq!(compare(&d, &e, vec![1, 2]).suggested_key, None);
    }
}

#[test]
fn automatic_key_checks_both_files_and_ignores_row_order() {
    let (_fa, a) = fixture("Ciudad,Pedido,Valor\nA,101,x\nB,102,y\nC,103,z\n");
    let (_fb, b) = fixture("Pedido,Ciudad,Valor\n103,A,x\n101,B,y\n102,C,z\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(1));
    for rows in ["101\n101\n103", "101\n\"\"\n103", "201\n202\n203"] {
        let (_fc, c) = fixture(&format!("Pedido\n{rows}\n"));
        assert_eq!(a.detect_diff_key(&c).unwrap(), None);
        assert_eq!(c.detect_diff_key(&a).unwrap(), None);
    }
}

#[test]
fn detects_keys_over_one_million_and_rejects_late_duplicates() {
    use std::fmt::Write as _;
    let mut rows = String::from("Pedido,Estado\n");
    for id in 0..1_000_005 {
        writeln!(rows, "P{id:07},OK").unwrap();
    }
    let (_fa, a) = fixture(&rows);
    let (_fb, b) = fixture(&rows);
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    b.edit(1_000_004, 0, "P1000003".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
}

#[test]
fn automatic_key_checks_unsorted_tail_and_entire_longer_file() {
    use std::fmt::Write as _;
    let mut rows = String::from("id,txt\n");
    for id in 0..4096 {
        writeln!(rows, "{id:04},z").unwrap();
    }
    let (_fa, a) = fixture(&rows);
    rows.push_str("5001,z\n5000,z\n");
    let (_fb, b) = fixture(&rows);
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    b.edit(4097, 0, "0002".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
    b.edit(4097, 0, "  ".into()).unwrap();
    assert_eq!(a.detect_diff_key(&b).unwrap(), None);
}

#[test]
fn indexed_blocks_compare_reordered_records_and_preserve_source_positions() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt,ignored\r\n");
    let mut right = left.clone();
    for i in 0..17_000 {
        writeln!(left, "{i:05},\"old,\ntext\",a\r").unwrap();
        let k = match i {
            0 => 1,
            1 => 0,
            _ => i,
        };
        let value = if matches!(k, 0 | 8191 | 8192 | 16999) {
            "new"
        } else {
            "\"old,\ntext\""
        };
        let ignored = if k == 99 { "b" } else { "a" };
        writeln!(right, "{k:05},{value},{ignored}\r").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let req = DiffRequest {
        case_sensitive: true,
        ..keyed()
    };
    let rules = folio_csv::engine::DiffRules {
        pairs: Some(vec![[0, 0], [1, 1]]),
        ..Default::default()
    };
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let report = a.diff_offline_with(&b, req.clone(), rules.clone()).unwrap();
    assert_eq!(report.summary.unchanged, 16996);
    let rows = report.page("all", 0).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r.row_a.unwrap(), r.row_b.unwrap()))
            .collect::<Vec<_>>(),
        [(1, 2), (8192, 8192), (8193, 8193), (17000, 17000)]
    );
    assert_eq!(rows[0].changes[0].before, "old,\ntext");
    b.edit(100, 1, "unsaved".into()).unwrap();
    assert_eq!(
        a.diff_offline_with(&b, req, rules)
            .unwrap()
            .summary
            .modified,
        5
    );
}

#[test]
fn indexed_blocks_reject_duplicates_across_boundaries_and_mismatched_keys() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt\n");
    for i in 0..16384 {
        writeln!(left, "{i:05},x").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&left.replace("08192,x", "08191,x"));
    let req = DiffRequest {
        case_sensitive: true,
        ..keyed()
    };
    assert_eq!(b.detect_diff_key(&b).unwrap(), None);
    assert!(
        b.diff_offline(&b, req.clone())
            .unwrap()
            .summary
            .repeated_key
    );
    let result = a.diff_offline(&b, req).unwrap();
    assert_eq!(
        (
            result.summary.added,
            result.summary.removed,
            result.summary.unchanged
        ),
        (1, 1, 16383)
    );
}

#[test]
fn shuffled_key_index_tracks_columns_source_and_edits() {
    use std::fmt::Write as _;
    let mut left = String::from("id,txt,ignored\n");
    let mut right = left.clone();
    for i in 0..20_001 {
        writeln!(left, "{i:06},old,a").unwrap();
        let k = 20_000 - i;
        let value = if k < 10_000 { "new" } else { "old" };
        let other = if k == 17_000 { "b" } else { "a" };
        writeln!(right, "{k:06},{value},{other}").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let (_fc, c) = fixture(&left);
    let compare = |other: &Document, column| {
        let req = DiffRequest {
            case_sensitive: true,
            ..keyed()
        };
        let rules = folio_csv::engine::DiffRules {
            pairs: Some(vec![[0, 0], [column, column]]),
            ..Default::default()
        };
        a.diff_offline_with(other, req, rules).unwrap()
    };
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let report = compare(&b, 1);
    assert_eq!(report.summary.modified, 10_000);
    assert_eq!(report.summary.unchanged, 10_001);
    let page = report.page("all", 9900).unwrap();
    assert_eq!(
        (page[99].row_a, page[99].row_b),
        (Some(10_000), Some(10_002))
    );
    assert_eq!(compare(&b, 2).summary.modified, 1);
    assert_eq!(compare(&c, 1).summary.unchanged, 20_001);
    b.edit(0, 1, "unsaved".into()).unwrap();
    assert_eq!(compare(&b, 1).summary.modified, 10_001);
    b.edit(0, 0, "another".into()).unwrap();
    let changed = compare(&b, 1).summary;
    assert_eq!(
        (changed.added, changed.removed, changed.modified),
        (1, 1, 10_000)
    );
}

#[test]
fn detects_case_variant_headers_and_checks_later_alternatives() {
    let (_fa, a) = fixture("pedido,Ciudad\nP1,Madrid\nP2,Vigo\nP3,Cadiz\n");
    let (_fb, b) = fixture("PEDIDO,Ciudad\nP3,Cadiz\nP1,Madrid\nP2,Vigo\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    let (_fc, c) = fixture("Ciudad,Estado,Pedido\nM,OK,1\nM,OK,2\nV,OK,3\nV,OK,4\n");
    let (_fd, d) = fixture("Ciudad,Estado,Pedido\nM,NO,1\nM,OK,2\nW,OK,3\nV,OK,4\n");
    let request = DiffRequest {
        key_column: Some("Ciudad".into()),
        case_sensitive: true,
    };
    assert_eq!(c.diff(&d, request.clone()).unwrap().suggested_key, Some(2));
    assert_eq!(
        c.diff_offline(&d, request).unwrap().summary.suggested_key,
        Some(2)
    );
}

#[test]
fn headers_reserve_exact_matches_before_folding_in_both_engines() {
    let (_fa, a) = fixture("id,ID,Ciudad\n1,A,Madrid\n2,B,Vigo\n");
    let (_fb, b) = fixture("ID,id,Ciudad\nB,2,Vigo\nA,1,Madrid\n");
    for (left, right) in [(&a, &b), (&b, &a)] {
        assert_eq!(left.detect_diff_key(right).unwrap(), Some(0));
        for case_sensitive in [true, false] {
            for name in ["id", "ID"] {
                let req = DiffRequest {
                    key_column: Some(name.into()),
                    case_sensitive,
                };
                let fast = left.diff(right, req.clone()).unwrap();
                let disk = left.diff_offline(right, req).unwrap();
                for s in [&fast, &disk.summary] {
                    assert_eq!(s.column_pairs, [[0, 1], [1, 0], [2, 2]]);
                    assert_eq!((s.added, s.removed, s.modified, s.unchanged), (0, 0, 0, 2));
                }
            }
        }
    }
    let (_fc, c) = fixture("Id,id,ID,Valor,Valor\nA,1,B,x,y\n");
    let (_fd, d) = fixture("id,ID,iD,Valor,Valor\n1,B,A,x,z\n");
    let summary = c.diff(&d, keyed()).unwrap();
    assert_eq!(
        summary.column_pairs,
        [[0, 2], [1, 0], [2, 1], [3, 3], [4, 4]]
    );
    assert_eq!(summary.samples[0].key, "1");
    assert_eq!(summary.samples[0].changes.len(), 1);
    assert_eq!(summary.samples[0].changes[0].column_a, 5);
}

#[test]
fn inferred_and_explicit_pairs_agree_without_folding_values() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("pedido,Ciudad\nP1,Madrid\nP2,Vigo\n");
    let (_fb, b) = fixture("Ciudad,PEDIDO\nVigo,P2\nmadrid,P1\n");
    assert_eq!(a.detect_diff_key(&b).unwrap(), Some(0));
    for case_sensitive in [true, false] {
        let req = DiffRequest {
            case_sensitive,
            key_column: Some("Pedido".into()),
        };
        let explicit = DiffRules {
            pairs: Some(vec![[0, 1], [1, 0]]),
            ..Default::default()
        };
        let automatic = a.diff(&b, req.clone()).unwrap();
        let manual = a.diff_with(&b, req.clone(), explicit).unwrap();
        let disk = a.diff_offline(&b, req).unwrap();
        for s in [&automatic, &manual, &disk.summary] {
            assert_eq!(s.column_pairs, [[0, 1], [1, 0]]);
            assert_eq!(s.modified, u64::from(case_sensitive));
            assert_eq!(s.added + s.removed, 0);
        }
    }
}

#[test]
fn compare_accepts_omitted_rules_as_automatic_pairs() {
    let action: Action = serde_json::from_value(serde_json::json!({
        "action":"compare","id":1,"other":2,"disk":true,
        "options":{"caseSensitive":true,"keyColumn":"pedido"}
    }))
    .unwrap();
    let Action::Compare { rules, .. } = action else {
        panic!("expected compare")
    };
    assert!(rules.pairs.is_none() && rules.keys.is_empty());
}

#[test]
fn new10_and_new11_disambiguate_excluded_only_and_b_only_duplicates() {
    use folio_csv::engine::DiffRules;
    // 1. NEW-10: duplicate excluded column reports positional label.
    let (_fa, a) = fixture("Valor,Valor,Pedido\n10,20,P1\n30,40,P2\n");
    let (_fb, b) = fixture("Valor,Valor,Pedido\n10,20,P1\n30,99,P2\n");
    let req = DiffRequest {
        case_sensitive: true,
        key_column: Some("Pedido".into()),
    };
    let rules = DiffRules {
        keys: vec![2],
        pairs: Some(vec![[1, 1], [2, 2]]),
        ..Default::default()
    };
    let quick = a.diff_with(&b, req.clone(), rules.clone()).unwrap();
    let disk = a.diff_offline_with(&b, req.clone(), rules).unwrap();
    assert_eq!(quick.ignored_columns, vec!["Valor (columna 1)"]);
    assert_eq!(disk.summary.ignored_columns, vec!["Valor (columna 1)"]);
    assert_eq!(quick.samples[0].changes[0].column, "Valor (columna 2)");
    assert_eq!(disk.page("all", 0).unwrap()[0].changes[0].column, "Valor (columna 2)");

    // 2. Non-contiguous duplicates in both files + unique extra columns kept plain.
    let (_fa, a) = fixture("Valor,Pedido,Valor,Unica\n10,P1,20,x\n30,P2,40,x\n");
    let (_fb, b) = fixture("Valor,Pedido,Valor,Unica\n10,P1,20,x\n30,P2,99,x\n");
    let req = DiffRequest {
        case_sensitive: true,
        key_column: Some("Pedido".into()),
    };
    let rules = DiffRules {
        keys: vec![1],
        pairs: Some(vec![[1, 1], [2, 2]]),
        ..Default::default()
    };
    let res = a.diff_offline_with(&b, req, rules).unwrap();
    assert_eq!(res.summary.ignored_columns, vec!["Valor (columna 1)", "Unica"]);
    assert_eq!(res.page("all", 0).unwrap()[0].changes[0].column, "Valor (columna 3)");

    // 3. NEW-11: duplicates ONLY in B, mapped manually to column 3 of B.
    let (_fa, a) = fixture("Pedido,Valor\nP1,20\nP2,40\n");
    let (_fb, b) = fixture("Pedido,Valor,Valor\nP1,10,20\nP2,30,99\n");
    let req = DiffRequest {
        case_sensitive: true,
        key_column: Some("Pedido".into()),
    };
    let rules = DiffRules {
        keys: vec![0],
        pairs: Some(vec![[0, 0], [1, 2]]),
        ..Default::default()
    };
    let quick = a.diff_with(&b, req.clone(), rules.clone()).unwrap();
    let disk = a.diff_offline_with(&b, req.clone(), rules).unwrap();
    assert_eq!(quick.samples[0].changes[0].column, "Valor → Valor (columna 3)");
    assert_eq!(disk.page("all", 0).unwrap()[0].changes[0].column, "Valor → Valor (columna 3)");
    assert_eq!(quick.only_in_b, vec!["Valor (columna 2)"]);
    assert_eq!(disk.summary.only_in_b, vec!["Valor (columna 2)"]);

    // Export CSV and TSV via Workspace preserve exact NEW-11 label.
    let ws = Workspace::default();
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let value = ws
            .dispatch(Action::Open {
                path: Some(path),
                format: Format::default(),
                replace: None,
            })
            .unwrap();
        let id = value["id"].as_u64().unwrap() as u32;
        while !ws.dispatch(Action::Status { id }).unwrap()["ready"]
            .as_bool()
            .unwrap()
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        id
    };
    let da = open("a.csv", "Pedido;Valor\nP1;20\nP2;40\n");
    let db = open("b.csv", "Pedido;Valor;Valor\nP1;10;20\nP2;30;99\n");
    let rep_val = ws
        .dispatch(Action::Compare {
            id: da,
            other: db,
            disk: true,
            options: DiffRequest {
                case_sensitive: true,
                key_column: Some("Pedido".into()),
            },
            rules: DiffRules {
                keys: vec![0],
                pairs: Some(vec![[0, 0], [1, 2]]),
                ..Default::default()
            },
        })
        .unwrap();
    let rep = rep_val["report"].as_u64().unwrap() as u32;
    let csv_path = dir.path().join("new11.csv");
    let tsv_path = dir.path().join("new11.tsv");
    ws.export_diff_csv(rep, "all", &csv_path).unwrap();
    ws.export_diff(rep, "all", &tsv_path).unwrap();
    let csv_text = std::fs::read_to_string(&csv_path).unwrap();
    let tsv_text = std::fs::read_to_string(&tsv_path).unwrap();
    assert!(csv_text.contains("Valor → Valor (columna 3)"), "{csv_text}");
    assert!(tsv_text.contains("Valor → Valor (columna 3)"), "{tsv_text}");

    // 4. Shifted duplicates in both files (A col 1 -> B col 2).
    let (_fa, a) = fixture("Valor,Valor,Pedido\n40,20,P1\n");
    let (_fb, b) = fixture("Valor,Valor,Pedido\n10,99,P1\n");
    let rules = DiffRules {
        keys: vec![2],
        pairs: Some(vec![[0, 1], [2, 2]]),
        ..Default::default()
    };
    let shifted = a.diff_offline_with(&b, req.clone(), rules).unwrap();
    assert_eq!(
        shifted.page("all", 0).unwrap()[0].changes[0].column,
        "Valor (columna 1) → Valor (columna 2)"
    );

    // 5. Inverted duplicate only in A (A has duplicate, B has unique).
    let (_fa, a) = fixture("Pedido,Valor,Valor\nP1,10,20\nP2,30,40\n");
    let (_fb, b) = fixture("Pedido,Valor\nP1,20\nP2,99\n");
    let rules = DiffRules {
        keys: vec![0],
        pairs: Some(vec![[0, 0], [2, 1]]),
        ..Default::default()
    };
    let a_only = a.diff_offline_with(&b, req, rules).unwrap();
    assert_eq!(a_only.page("all", 0).unwrap()[0].changes[0].column, "Valor (columna 3)");
    assert_eq!(a_only.summary.only_in_a, vec!["Valor (columna 2)"]);
    assert!(a_only.summary.only_in_b.is_empty());
}

#[test]
fn new13_case_insensitive_fast_path_handles_shuffled_mixed_case_unicode_and_collisions() {
    use std::fmt::Write as _;
    let n = 10_000usize;
    let mut left = String::from("id,ciudad,estado,extra\n");
    let mut right = String::from("id,ciudad,estado,extra\n");
    let mut keys: Vec<String> = (0..n)
        .map(|i| match i % 5 {
            0 => format!("PED-{i:06}"),
            1 => format!("ped-{i:06}"),
            2 => format!("Ped_{i:06}"), // contains '_' in ASCII gap 91..=96
            3 => format!("Ñ-{i:06}"),
            _ => format!("ß-{i:06}"),
        })
        .collect();
    // Deterministic permutation of B
    let mut idx: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        let j = (i * 2654435761usize + 17) % (i + 1);
        idx.swap(i, j);
    }
    let mut expected_mods = 0u64;
    for (i, key) in keys.iter().enumerate().take(n) {
        let city = if i % 3 == 0 { "Cádiz" } else { "Madrid" };
        writeln!(left, "{},{city},OK,v{i}", key).unwrap();
    }
    for &i in &idx {
        // Flip key casing on some rows to ensure case-insensitive join matches them
        let k_b = match i % 5 {
            0 => keys[i].to_lowercase(),
            1 => keys[i].to_uppercase(),
            2 => keys[i].to_uppercase(),
            3 => keys[i].replace('Ñ', "ñ"),
            _ => keys[i].replace('ß', "ẞ"),
        };
        let city_b = if i % 3 == 0 { "CÁDIZ" } else { "MADRID" };
        let (state_b, is_mod) = if i % 100 == 0 { ("MOD", true) } else { ("ok", false) };
        if is_mod {
            expected_mods += 1;
        }
        writeln!(right, "{k_b},{city_b},{state_b},V{i}").unwrap();
    }
    let (_fa, a) = fixture(&left);
    let (_fb, b) = fixture(&right);
    let req_ci = DiffRequest {
        case_sensitive: false,
        key_column: Some("id".into()),
    };
    let fast_ci = a.diff(&b, req_ci.clone()).unwrap();
    let disk_ci = a.diff_offline(&b, req_ci).unwrap();
    assert_eq!(disk_ci.summary.added, fast_ci.added);
    assert_eq!(disk_ci.summary.removed, fast_ci.removed);
    assert_eq!(disk_ci.summary.modified, expected_mods);
    assert_eq!(disk_ci.summary.unchanged, n as u64 - expected_mods);
    assert_eq!(disk_ci.summary.modified, fast_ci.modified);
    assert_eq!(disk_ci.summary.unchanged, fast_ci.unchanged);
    assert!(!disk_ci.summary.repeated_key);

    // Also test differential equivalence across all 100 modified rows.
    let mut got_keys: Vec<String> = Vec::new();
    let mut start = 0;
    loop {
        let page = disk_ci.page("all", start).unwrap();
        if page.is_empty() {
            break;
        }
        for row in &page {
            assert_eq!(row.kind, "modified");
            assert_eq!(row.changes.len(), 1);
            assert_eq!(row.changes[0].column, "estado");
            got_keys.push(row.key.to_lowercase());
        }
        start += page.len() as u64;
    }
    assert_eq!(got_keys.len() as u64, expected_mods);

    // Case-folding collision (ABC and abc, plus ß and ẞ) MUST fall back safely and flag repeated_key.
    keys[1] = "ABC".into();
    keys[2] = "abc".into();
    let mut col_a = String::from("id,val\n");
    let mut col_b = String::from("id,val\n");
    for i in 0..9000usize {
        let k = if i == 1 {
            "ABC".to_string()
        } else if i == 2 {
            "abc".to_string()
        } else if i == 3 {
            "ßX".to_string()
        } else if i == 4 {
            "ẞX".to_string()
        } else {
            format!("K-{i:06}")
        };
        writeln!(col_a, "{k},v{i}").unwrap();
        writeln!(col_b, "{k},{}", if i == 2 { "diff" } else { "v" }).unwrap();
    }
    let (_fca, ca) = fixture(&col_a);
    let (_fcb, cb) = fixture(&col_b);
    let req_ci2 = DiffRequest {
        case_sensitive: false,
        key_column: Some("id".into()),
    };
    let fast_col = ca.diff(&cb, req_ci2.clone()).unwrap();
    let disk_col = ca.diff_offline(&cb, req_ci2).unwrap();
    assert!(disk_col.summary.repeated_key);
    assert_eq!(
        (disk_col.summary.added, disk_col.summary.removed, disk_col.summary.modified, disk_col.summary.unchanged),
        (fast_col.added, fast_col.removed, fast_col.modified, fast_col.unchanged)
    );
}

#[test]
fn new13_differential_random_datasets_match_reference_engine() {
    use std::fmt::Write as _;
    let mut seed = 0x2017_c0de_u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        seed
    };
    let n = 8_500usize;
    for case_sensitive in [true, false] {
        let mut left = String::from("id,ciudad,estado,nota\n");
        let mut right = String::from("id,ciudad,estado,nota\n");
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            let j = (next() as usize) % (i + 1);
            order.swap(i, j);
        }
        let mut keys = Vec::with_capacity(n);
        let mut class_counts = [0usize; 4];
        for i in 0..n {
            let class = ((next() >> 32) % 4) as usize;
            class_counts[class] += 1;
            let k = match class {
                0 => format!("ID-{i:06}"),
                1 => format!("id-{i:06}"),
                2 => format!("İ-{i:05}"),
                _ => format!("ñ-{i:06}"),
            };
            let city = if (next() >> 32) % 2 == 0 { "Madrid" } else { "Cádiz" };
            let state = if (next() >> 32) % 2 == 0 { "OK" } else { "Pend" };
            let note = if (next() >> 32) % 20 == 0 { "\"a;b\"" } else { "x" };
            writeln!(left, "{k},{city},{state},{note}").unwrap();
            keys.push((k, city, state, note));
        }
        assert!(
            class_counts.iter().all(|&c| c > 0),
            "expected all 4 key classes to appear: {class_counts:?}"
        );
        for &i in &order {
            let (ref k, city, state, note) = keys[i];
            let k2 = if (next() >> 32) % 3 == 0 { k.to_lowercase() } else { k.to_uppercase() };
            let city2 = if (next() >> 32) % 4 == 0 { city.to_uppercase() } else { city.to_owned() };
            let state2 = if (next() >> 32) % 25 == 0 { "CHANGED" } else { state };
            let note2 = if (next() >> 32) % 50 == 0 { "\"c;d\"" } else { note };
            writeln!(right, "{k2},{city2},{state2},{note2}").unwrap();
        }
        let (_fa, a) = fixture(&left);
        let (_fb, b) = fixture(&right);
        let req = DiffRequest {
            case_sensitive,
            key_column: Some("id".into()),
        };
        let reference = a.diff(&b, req.clone()).unwrap();
        let disk = a.diff_offline(&b, req).unwrap();
        assert_eq!(
            (disk.summary.added, disk.summary.removed, disk.summary.modified, disk.summary.unchanged),
            (reference.added, reference.removed, reference.modified, reference.unchanged),
            "mismatch for case_sensitive={case_sensitive}"
        );
        assert_eq!(disk.summary.repeated_key, reference.repeated_key);
    }
}

#[test]
fn new13_alphabetic_delimiter_never_skips_shifted_fields() {
    use std::fmt::Write as _;
    let open_sep = |text: &str, sep: &str| {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
        let format = Format {
            separator: Some(sep.into()),
            ..Default::default()
        };
        let doc = Document::open(Some(file.path().to_path_buf()), format).unwrap();
        while !doc.status().ready {
            std::thread::sleep(Duration::from_millis(2));
        }
        (file, doc)
    };
    for (n, sep, reverse) in [
        (8_191usize, "X", false),
        (8_192usize, "X", false),
        (8_192usize, "x", false),
        (9_000usize, "X", false),
        (9_000usize, "X", true),
    ] {
        let other_sep = if sep == "X" { "x" } else { "X" };
        let mut left = format!("ID{sep}V{sep}W\n");
        let mut right = left.clone();
        for i in 0..n {
            writeln!(left, "{i}{sep}ab{sep}cd{other_sep}ef").unwrap();
        }
        let rows: Vec<usize> = if reverse { (0..n).rev().collect() } else { (0..n).collect() };
        for i in rows {
            if i == 5 {
                writeln!(right, "{i}{sep}ab{other_sep}cd{sep}ef").unwrap();
            } else {
                writeln!(right, "{i}{sep}ab{sep}cd{other_sep}ef").unwrap();
            }
        }
        let (_fa, a) = open_sep(&left, sep);
        let (_fb, b) = open_sep(&right, sep);
        let req = DiffRequest {
            case_sensitive: false,
            key_column: Some("ID".into()),
        };
        let quick = a.diff(&b, req.clone()).unwrap();
        let disk = a.diff_offline(&b, req).unwrap();
        assert_eq!(quick.modified, 1, "quick n={n} sep={sep} rev={reverse}");
        assert_eq!(disk.summary.modified, 1, "disk n={n} sep={sep} rev={reverse}");
        assert_eq!(disk.summary.unchanged, n as u64 - 1);
        let row = &disk.page("all", 0).unwrap()[0];
        assert_eq!(row.changes.len(), 2);
        assert_eq!(row.changes[0].after, format!("ab{other_sep}cd"));
        assert_eq!(row.changes[1].before, format!("cd{other_sep}ef"));
    }
}

#[test]
fn new10_11_literal_column_suffix_never_collides() {
    let (_fa, a) = fixture("ID,Valor,Valor,Valor (columna 2)\nP1,10,20,30\n");
    let (_fb, b) = fixture("ID,Valor,Valor,Valor (columna 2)\nP1,11,20,31\n");
    let req = DiffRequest {
        case_sensitive: true,
        key_column: Some("ID".into()),
    };
    let quick = a.diff(&b, req.clone()).unwrap();
    let disk = a.diff_offline(&b, req).unwrap();
    let qcols: Vec<&str> = quick.samples[0].changes.iter().map(|c| c.column.as_str()).collect();
    let dpage = disk.page("all", 0).unwrap();
    let dcols: Vec<&str> = dpage[0]
        .changes
        .iter()
        .map(|c| c.column.as_str())
        .collect();
    assert_eq!(qcols, vec!["Valor (columna 2)", "Valor (columna 2) (columna 4)"]);
    assert_eq!(dcols, vec!["Valor (columna 2)", "Valor (columna 2) (columna 4)"]);
}

#[test]
fn arrow_label_collisions_are_disambiguated_in_auto_and_manual_modes() {
    use folio_csv::engine::DiffRules;
    use std::collections::HashSet;

    let parse_cols = |path: &std::path::Path, delimiter: u8| -> Vec<(String, String, String)> {
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .from_path(path)
            .unwrap();
        assert_eq!(
            rdr.headers().unwrap().iter().collect::<Vec<_>>(),
            vec!["Tipo", "Clave", "Columna", "Antes", "Después"]
        );
        rdr.records()
            .map(|rec| {
                let r = rec.unwrap();
                (r[2].to_owned(), r[3].to_owned(), r[4].to_owned())
            })
            .collect()
    };

    let open_ws = |ws: &Workspace, dir: &std::path::Path, name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        let value = ws
            .dispatch(Action::Open {
                path: Some(path),
                format: Format {
                    separator: Some(";".into()),
                    ..Default::default()
                },
                replace: None,
            })
            .unwrap();
        let id = value["id"].as_u64().unwrap() as u32;
        while !ws.dispatch(Action::Status { id }).unwrap()["ready"]
            .as_bool()
            .unwrap()
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        id
    };

    let fixture_semi = |text: &str| {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(text.as_bytes()).unwrap();
        let doc = Document::open(
            Some(f.path().to_owned()),
            Format {
                separator: Some(";".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !doc.status().ready {
            assert!(Instant::now() < deadline && doc.status().error.is_none());
            std::thread::sleep(Duration::from_millis(5));
        }
        (f, doc)
    };

    // 1. Automatic pairing collision (Codex audit218 auto0.csv / auto1.csv).
    let auto_a = "ID;Valor;Valor → Valor (columna 2)\nP1;10;20\n";
    let auto_b = "ID;Valor;Valor;Valor → Valor (columna 2)\nP1;11;0;21\n";
    let (_fa, a) = fixture_semi(auto_a);
    let (_fb, b) = fixture_semi(auto_b);
    let req = DiffRequest {
        case_sensitive: true,
        key_column: Some("ID".into()),
    };
    let quick = a.diff(&b, req.clone()).unwrap();
    let disk = a.diff_offline(&b, req.clone()).unwrap();
    let expected_auto = vec![
        ("Valor (columna 2) → Valor (columna 2)".to_owned(), "10".to_owned(), "11".to_owned()),
        ("Valor → Valor (columna 2)".to_owned(), "20".to_owned(), "21".to_owned()),
    ];
    for changes in [&quick.samples[0].changes, &disk.page("all", 0).unwrap()[0].changes] {
        let got: Vec<_> = changes
            .iter()
            .map(|c| (c.column.clone(), c.before.clone(), c.after.clone()))
            .collect();
        assert_eq!(got, expected_auto);
        let idxs: Vec<_> = changes.iter().map(|c| (c.column_a, c.column_b)).collect();
        assert_eq!(idxs, vec![(2, 2), (3, 4)]);
        let uniq: HashSet<_> = changes.iter().map(|c| c.column.as_str()).collect();
        assert_eq!(uniq.len(), changes.len());
    }

    // Export CSV and TSV via Workspace and verify real delimiters and unique labels.
    let ws = Workspace::default();
    let dir = tempfile::tempdir().unwrap();
    let da = open_ws(&ws, dir.path(), "auto0.csv", auto_a);
    let db = open_ws(&ws, dir.path(), "auto1.csv", auto_b);
    let rep_auto = ws
        .dispatch(Action::Compare {
            id: da,
            other: db,
            disk: true,
            options: req.clone(),
            rules: DiffRules::default(),
        })
        .unwrap()["report"]
        .as_u64()
        .unwrap() as u32;
    let auto_csv = dir.path().join("auto.csv");
    let auto_tsv = dir.path().join("auto.tsv");
    ws.export_diff_csv(rep_auto, "all", &auto_csv).unwrap();
    ws.export_diff(rep_auto, "all", &auto_tsv).unwrap();
    assert_eq!(parse_cols(&auto_csv, b','), expected_auto);
    assert_eq!(parse_cols(&auto_tsv, b'\t'), expected_auto);

    // 2. Manual pairing collision (Codex audit218 flecha0.csv / flecha1.csv).
    let man_a = "ID;Valor;Valor → Valor (columna 3)\nP1;10;20\n";
    let man_b = "ID;Valor;Valor;Otro\nP1;0;11;21\n";
    let man_rules = DiffRules {
        keys: vec![0],
        pairs: Some(vec![[0, 0], [1, 2], [2, 3]]),
        ..Default::default()
    };
    let (_fma, ma) = fixture_semi(man_a);
    let (_fmb, mb) = fixture_semi(man_b);
    let mquick = ma.diff_with(&mb, req.clone(), man_rules.clone()).unwrap();
    let mdisk = ma.diff_offline_with(&mb, req.clone(), man_rules.clone()).unwrap();
    let expected_man = vec![
        ("Valor (columna 2) → Valor (columna 3)".to_owned(), "10".to_owned(), "11".to_owned()),
        ("Valor → Valor (columna 3)".to_owned(), "20".to_owned(), "21".to_owned()),
    ];
    for changes in [&mquick.samples[0].changes, &mdisk.page("all", 0).unwrap()[0].changes] {
        let got: Vec<_> = changes
            .iter()
            .map(|c| (c.column.clone(), c.before.clone(), c.after.clone()))
            .collect();
        assert_eq!(got, expected_man);
        let idxs: Vec<_> = changes.iter().map(|c| (c.column_a, c.column_b)).collect();
        assert_eq!(idxs, vec![(2, 3), (3, 4)]);
    }
    let dma = open_ws(&ws, dir.path(), "flecha0.csv", man_a);
    let dmb = open_ws(&ws, dir.path(), "flecha1.csv", man_b);
    let rep_man = ws
        .dispatch(Action::Compare {
            id: dma,
            other: dmb,
            disk: true,
            options: req.clone(),
            rules: man_rules,
        })
        .unwrap()["report"]
        .as_u64()
        .unwrap() as u32;
    let man_csv = dir.path().join("flecha.csv");
    let man_tsv = dir.path().join("flecha.tsv");
    ws.export_diff_csv(rep_man, "all", &man_csv).unwrap();
    ws.export_diff(rep_man, "all", &man_tsv).unwrap();
    assert_eq!(parse_cols(&man_csv, b','), expected_man);
    assert_eq!(parse_cols(&man_tsv, b'\t'), expected_man);

    // 3. Adversarial: double & chained literal arrow collisions preserve all 3 literals.
    let chain_a = "ID;Valor;Valor → Valor (columna 2);Valor (columna 2) → Valor (columna 2);Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2)\nP1;1;2;3;4\n";
    let chain_b = "ID;Valor;Valor;Valor → Valor (columna 2);Valor (columna 2) → Valor (columna 2);Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2)\nP1;10;0;20;30;40\n";
    let (_fca, ca) = fixture_semi(chain_a);
    let (_fcb, cb) = fixture_semi(chain_b);
    let cquick = ca.diff(&cb, req.clone()).unwrap();
    let cdisk = ca.diff_offline(&cb, req.clone()).unwrap();
    let expected_chain = vec![
        "Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2) (columna 2 → columna 2)",
        "Valor → Valor (columna 2)",
        "Valor (columna 2) → Valor (columna 2)",
        "Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2)",
    ];
    for changes in [&cquick.samples[0].changes, &cdisk.page("all", 0).unwrap()[0].changes] {
        let cols: Vec<&str> = changes.iter().map(|c| c.column.as_str()).collect();
        assert_eq!(cols, expected_chain);
        assert_eq!(cols.iter().collect::<HashSet<_>>().len(), cols.len());
    }

    // 4. Adversarial: duplicates on BOTH sides (dup_a=true, dup_b=true) colliding with literal arrow header.
    let both_a = "ID;Valor;Valor;Valor (columna 2) → Valor (columna 3)\nP1;1;2;3\n";
    let both_b = "ID;Valor;Valor;Otro\nP1;20;10;30\n";
    let both_rules = DiffRules {
        keys: vec![0],
        pairs: Some(vec![[0, 0], [1, 2], [2, 1], [3, 3]]),
        ..Default::default()
    };
    let (_fba, ba) = fixture_semi(both_a);
    let (_fbb, bb) = fixture_semi(both_b);
    let bquick = ba.diff_with(&bb, req.clone(), both_rules.clone()).unwrap();
    let bdisk = ba.diff_offline_with(&bb, req.clone(), both_rules).unwrap();
    let expected_both = vec![
        "Valor (columna 2) → Valor (columna 3) (columna 2 → columna 3)",
        "Valor (columna 3) → Valor (columna 2)",
        "Valor (columna 2) → Valor (columna 3)",
    ];
    for changes in [&bquick.samples[0].changes, &bdisk.page("all", 0).unwrap()[0].changes] {
        let cols: Vec<&str> = changes.iter().map(|c| c.column.as_str()).collect();
        assert_eq!(cols, expected_both);
        assert_eq!(cols.iter().collect::<HashSet<_>>().len(), cols.len());
    }

    // 5. Adversarial: inverted column order in A (literal arrow header precedes "Valor").
    let inv_a = "ID;Valor → Valor (columna 2);Valor\nP1;20;10\n";
    let inv_b = "ID;Valor;Valor;Valor → Valor (columna 2)\nP1;11;0;21\n";
    let (_fia, ia) = fixture_semi(inv_a);
    let (_fib, ib) = fixture_semi(inv_b);
    let iquick = ia.diff(&ib, req.clone()).unwrap();
    let idisk = ia.diff_offline(&ib, req).unwrap();
    let expected_inv = vec![
        "Valor → Valor (columna 2)",
        "Valor (columna 3) → Valor (columna 2)",
    ];
    for changes in [&iquick.samples[0].changes, &idisk.page("all", 0).unwrap()[0].changes] {
        let cols: Vec<&str> = changes.iter().map(|c| c.column.as_str()).collect();
        assert_eq!(cols, expected_inv);
        assert_eq!(cols.iter().collect::<HashSet<_>>().len(), cols.len());
    }
}

#[test]
fn literal_bom_and_late_duplicate_survive_disk_sort() {
    let (_fa, a) = fixture("id,val\na,1\n\u{feff}b,2\n");
    let (_fb, b) = fixture("id,val\n\u{feff}b,2\n");
    for (x, y, added, removed) in [(&a, &b, 0, 1), (&b, &a, 1, 0)] {
        let fast = x.diff(y, keyed()).unwrap();
        let disk = x.diff_offline(y, keyed()).unwrap();
        for r in [&fast, &disk.summary] {
            assert_eq!(
                (r.added, r.removed, r.unchanged, r.modified),
                (added, removed, 1, 0)
            );
        }
    }
    let data = (0..510).map(|i| format!("{i},1\n")).collect::<String>();
    let (_fc, c) = fixture(&format!("id,val\n{data}late,1\nlate,2\n"));
    assert!(a.diff(&c, keyed()).unwrap().repeated_key);
}

#[test]
fn canonical_unicode_scientific_dates_and_fine_tolerance() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) =
        fixture("id,v\na,café\nb,straße\nc,1e3\nd,2024-03-01 00:00:00\ne,1.00000000000000001\n");
    let (_fb, b) = fixture(
        "id,v\na,cafe\u{301}\nb,STRASSE\nc,1000\nd,2024-03-01T00:00:00Z\ne,1.00000000000000002\n",
    );
    let mut rules = DiffRules {
        absolute: 1e-16,
        ..Default::default()
    };
    rules.normalization.formats = true;
    assert_eq!(
        a.diff_with(&b, keyed(), rules.clone()).unwrap().unchanged,
        5
    );
    assert_eq!(
        a.diff_offline_with(&b, keyed(), rules)
            .unwrap()
            .summary
            .unchanged,
        5
    );
}

#[test]
fn exact_scientific_and_fractional_tolerance_in_both_modes() {
    use folio_csv::engine::DiffRules;
    let (_fa, a) = fixture("id,v\na,0e0\nb,10000000000000001e0\nc,1000000000000000.00\nd,1.0\ne,2024-01-01 12:00:00\n");
    let (_fb, b) = fixture("id,v\na,0.001\nb,10000000000000002e0\nc,1000000000000000.29\nd,1.000000000000000000000000000000000000001\ne,2024-01-01T12:00:00\n");
    let mut rules = DiffRules { absolute: 0.29, ..Default::default() };
    rules.normalization.formats = true;
    rules.normalization.ignore_spaces = true;
    let fast = a.diff_with(&b, keyed(), rules.clone()).unwrap();
    let disk = a.diff_offline_with(&b, keyed(), rules).unwrap();
    for r in [&fast, &disk.summary] {
        assert_eq!((r.unchanged, r.modified), (4,1));
    }
    assert_eq!(fast.samples[0].key, "b");
    assert_eq!(disk.page("all", 0).unwrap()[0].key, "b");
}

#[test]
fn capped_b_only_keys_still_match_late_a_rows() {
    let (_fa, a) = fixture("id,v\na,1\n");
    let mut right = String::from("id,v\n");
    for i in 0..20000 {
        right.push_str(&format!("b{i},2\n"));
    }
    right.push_str("a,1\nb600,3\n");
    let (_fb, b) = fixture(&right);
    let r = a.diff(&b, keyed()).unwrap();
    assert_eq!((r.added, r.removed, r.unchanged), (20001, 0, 1));
    assert!(r.samples_capped && r.key_capped && r.repeated_key);
}
