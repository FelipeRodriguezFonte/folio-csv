use folio_csv::{
    engine::{
        sanitize_filename_segment, ConcatRequest, Format, JoinRequest, SplitRequest,
    },
    filter::{Group, Query, Rule},
    workspace::{Action, Workspace},
};
use std::path::Path;
use std::time::{Duration, Instant};

fn open_doc(ws: &Workspace, dir: &Path, name: &str, content: &str) -> u32 {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    let res = ws
        .dispatch(Action::Open {
            path: Some(path),
            format: Format {
                separator: Some(",".into()),
                ..Default::default()
            },
            replace: None,
        })
        .unwrap();
    let id = res["id"].as_u64().unwrap() as u32;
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
}

fn read_csv(path: &Path, delim: u8) -> (Vec<String>, Vec<Vec<String>>) {
    let mut r = csv::ReaderBuilder::new()
        .delimiter(delim)
        .from_path(path)
        .unwrap();
    let headers = r
        .headers()
        .unwrap()
        .iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let rows = r
        .records()
        .map(|rec| rec.unwrap().iter().map(str::to_owned).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    (headers, rows)
}

#[test]
fn join_modes_composite_keys_trim_case_and_pending_edits() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let a = open_doc(
        &ws,
        dir.path(),
        "a.csv",
        "id,sub,val\n1, x ,old\n2,y,onlyA\n3,z,dup1\n3,z,dup2\n",
    );
    let b = open_doc(
        &ws,
        dir.path(),
        "b.csv",
        "id,sub,val,extra\n1,X,b1,e1\n3,Z,b3a,e3a\n3,Z,b3b,e3b\n4,w,onlyB,e4\n",
    );
    // Unsaved edit in A must appear in the joined output.
    ws.dispatch(Action::Edit {
        id: a,
        row: 0,
        column: 2,
        value: "editedA".into(),
    })
    .unwrap();

    let base = |kind: &str| JoinRequest {
        kind: kind.into(),
        left_keys: vec![0, 1],
        right_keys: vec![0, 1],
        case_sensitive: false,
        trim_keys: true,
        right_columns: None,
        suffix_b: "_B".into(),
        format: "csv".into(),
        bom: false,
    };

    // INNER (hash path)
    let p_inner = ws
        .dispatch(Action::JoinPreview {
            id: a,
            other: b,
            options: base("inner"),
        })
        .unwrap();
    assert_eq!(p_inner["columns"], serde_json::json!(["id", "sub", "val", "val_B", "extra"]));
    assert_eq!(p_inner["matchedRows"], 3);
    assert_eq!(p_inner["unmatchedA"], 1);
    assert_eq!(p_inner["unmatchedB"], 1);
    assert_eq!(p_inner["outputRows"], 5);
    assert_eq!(p_inner["manyToManyKeys"], 1);
    assert_eq!(p_inner["rows"][0][2], "editedA");
    assert_eq!(p_inner["rows"][0][3], "b1");

    // LEFT export (hash path)
    let left_out = dir.path().join("left.csv");
    let left_res = ws.export_join(a, b, base("left"), &left_out).unwrap();
    assert_eq!(left_res.output_rows, 6);
    assert_eq!(left_res.unmatched_a, 1);
    assert_eq!(left_res.unmatched_b, 1);
    let (h, rows) = read_csv(&left_out, b',');
    assert_eq!(h, vec!["id", "sub", "val", "val_B", "extra"]);
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().any(|r| r[0] == "2" && r[3].is_empty() && r[4].is_empty()));

    // ANTI-LEFT
    let anti_out = dir.path().join("anti.tsv");
    let mut anti_req = base("anti_left");
    anti_req.format = "tsv".into();
    let anti_res = ws.export_join(a, b, anti_req, &anti_out).unwrap();
    assert_eq!(anti_res.output_rows, 1);
    assert_eq!(anti_res.unmatched_b, 1);
    let (h, rows) = read_csv(&anti_out, b'\t');
    assert_eq!(h, vec!["id", "sub", "val"]);
    assert_eq!(rows, vec![vec!["2", "y", "onlyA"]]);

    // RIGHT (external merge sort path)
    let right_out = dir.path().join("right.csv");
    let right_res = ws.export_join(a, b, base("right"), &right_out).unwrap();
    assert_eq!(right_res.matched_rows, 3);
    assert_eq!(right_res.unmatched_b, 1);
    assert_eq!(right_res.output_rows, 6);
    let (_, rrows) = read_csv(&right_out, b',');
    assert!(rrows.iter().any(|r| r[0] == "4" && r[1] == "w" && r[3] == "onlyB"));

    // FULL (external merge sort path)
    let full_out = dir.path().join("full.csv");
    let full_res = ws.export_join(a, b, base("full"), &full_out).unwrap();
    assert_eq!(full_res.matched_rows, 3);
    assert_eq!(full_res.unmatched_a, 1);
    assert_eq!(full_res.unmatched_b, 1);
    assert_eq!(full_res.output_rows, 7);
    assert_eq!(full_res.many_to_many_keys, 1);
    let (_, frows) = read_csv(&full_out, b',');
    assert!(frows.iter().any(|r| r[0] == "4" && r[1] == "w" && r[3] == "onlyB"));

    // Case-sensitive should fail to match " x " vs "X".
    let mut sens = base("inner");
    sens.case_sensitive = true;
    let p_sens = ws
        .dispatch(Action::JoinPreview {
            id: a,
            other: b,
            options: sens,
        })
        .unwrap();
    assert_eq!(p_sens["outputRows"], 0);
}

#[test]
fn join_composite_keys_never_collide_and_disambiguate_headers() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let a = open_doc(&ws, dir.path(), "a.csv", "k1,k2,v\na:b,c,1\na,b:c,2\n");
    let b = open_doc(&ws, dir.path(), "b.csv", "k1,k2,v,v_B\na,b:c,B2,X\na:b,c,B1,Y\n");
    let out = dir.path().join("out.csv");
    let req = JoinRequest {
        kind: "inner".into(),
        left_keys: vec![0, 1],
        right_keys: vec![0, 1],
        suffix_b: "_B".into(),
        format: "csv".into(),
        ..Default::default()
    };
    let res = ws.export_join(a, b, req, &out).unwrap();
    assert_eq!(res.output_rows, 2);
    let (h, rows) = read_csv(&out, b',');
    assert_eq!(h, vec!["k1", "k2", "v", "v_B", "v_B_B"]);
    assert_eq!(rows[0], vec!["a:b", "c", "1", "B1", "Y"]);
    assert_eq!(rows[1], vec!["a", "b:c", "2", "B2", "X"]);

    // Reject overwriting an open source file.
    let err = ws.export_join(a, b, JoinRequest { kind: "inner".into(), left_keys: vec![0], right_keys: vec![0], ..Default::default() }, &dir.path().join("a.csv"));
    assert!(err.is_err());

    #[cfg(unix)]
    {
        let victim = dir.path().join("victim.csv");
        std::fs::write(&victim, "keep").unwrap();
        let link = dir.path().join("join_link.csv");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let err = ws.export_join(
            a,
            b,
            JoinRequest {
                kind: "inner".into(),
                left_keys: vec![0],
                right_keys: vec![0],
                ..Default::default()
            },
            &link,
        );
        assert!(err.is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }
}

#[test]
fn concat_union_intersection_positional_dedup_and_filtered() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let a = open_doc(
        &ws,
        dir.path(),
        "a.csv",
        "id,city,onlyA\n1,Madrid,x\n2,Vigo,y\n1,Madrid,x\n",
    );
    let b = open_doc(
        &ws,
        dir.path(),
        "b.csv",
        "CITY,id,onlyB\nMadrid,1,z\nSevilla,3,w\n",
    );

    // Union with colliding source column name and deduplication.
    let union_out = dir.path().join("union.csv");
    let ureq = ConcatRequest {
        mode: "union".into(),
        case_sensitive: false,
        source_column: Some("id".into()),
        deduplicate: true,
        filtered_only: false,
        format: "csv".into(),
        bom: false,
    };
    let ures = ws.export_concat(&[a, b], ureq, &union_out).unwrap();
    assert_eq!(ures.columns[0], "id_2");
    assert_eq!(ures.duplicates_removed, 1);
    assert_eq!(ures.output_rows, 4);
    let (h, rows) = read_csv(&union_out, b',');
    assert_eq!(h, vec!["id_2", "id", "city", "onlyA", "onlyB"]);
    assert_eq!(rows[0][0], "a.csv");
    assert_eq!(rows[3][0], "b.csv");

    // Intersection exposes omitted columns explicitly and deduplicates across files.
    let inter_out = dir.path().join("inter.csv");
    let ireq = ConcatRequest {
        mode: "intersection".into(),
        case_sensitive: false,
        source_column: None,
        deduplicate: true,
        filtered_only: false,
        format: "csv".into(),
        bom: false,
    };
    let ires = ws.export_concat(&[a, b], ireq, &inter_out).unwrap();
    assert_eq!(ires.columns, vec!["id", "city"]);
    assert_eq!(ires.omitted_columns, vec!["onlyA", "onlyB"]);
    assert_eq!(ires.duplicates_removed, 2);
    assert_eq!(ires.output_rows, 3);

    // Case-sensitive intersection with no common headers must fail clearly.
    let c = open_doc(&ws, dir.path(), "c.csv", "FOO,BAR\n1,2\n");
    assert!(ws
        .dispatch(Action::ConcatPreview {
            ids: vec![a, c],
            options: ConcatRequest {
                mode: "intersection".into(),
                case_sensitive: true,
                ..Default::default()
            },
        })
        .is_err());

    // Positional mode pads missing columns.
    let pos_out = dir.path().join("pos.csv");
    let pres = ws
        .export_concat(
            &[a, c],
            ConcatRequest {
                mode: "positional".into(),
                ..Default::default()
            },
            &pos_out,
        )
        .unwrap();
    assert_eq!(pres.columns, vec!["id", "city", "onlyA"]);
    let (_, prows) = read_csv(&pos_out, b',');
    assert_eq!(prows[3], vec!["1", "2", ""]);

    // Filtered-only concat honors the active filter on A.
    ws.dispatch(Action::Query {
        id: a,
        query: Query {
            search: "Vigo".into(),
            case_sensitive: false,
            groups: vec![],
            mode: "all".into(),
        },
        sort: None,
        sorts: vec![],
    })
    .unwrap();
    let fprev = ws
        .dispatch(Action::ConcatPreview {
            ids: vec![a, b],
            options: ConcatRequest {
                mode: "union".into(),
                filtered_only: true,
                ..Default::default()
            },
        })
        .unwrap();
    assert_eq!(fprev["totalInputRows"], 3);

    #[cfg(unix)]
    {
        let victim = dir.path().join("cvictim.csv");
        std::fs::write(&victim, "keep").unwrap();
        let link = dir.path().join("clink.csv");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(ws
            .export_concat(
                &[a, b],
                ConcatRequest {
                    mode: "union".into(),
                    ..Default::default()
                },
                &link
            )
            .is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }
}

#[test]
fn sanitize_filename_handles_traversal_reserved_names_and_unicode() {
    assert_eq!(sanitize_filename_segment("../etc/passwd"), "_etc_passwd");
    assert_eq!(sanitize_filename_segment("a\\b:c*d?e\"f<g>h|i"), "a_b_c_d_e_f_g_h_i");
    assert_eq!(sanitize_filename_segment("   ...   "), "vacio");
    assert_eq!(sanitize_filename_segment("CON"), "_CON");
    assert_eq!(sanitize_filename_segment("nul.txt"), "_nul.txt");
    assert_eq!(sanitize_filename_segment("com1"), "_com1");
    let long_emoji = "🚀".repeat(80);
    let cleaned = sanitize_filename_segment(&long_emoji);
    assert!(cleaned.len() <= 120);
    assert_eq!(cleaned.chars().count(), 30);
}

#[test]
fn split_by_rows_parts_and_column_with_case_collisions_and_safety_checks() {
    let dir = tempfile::tempdir().unwrap();
    let out_rows = tempfile::tempdir().unwrap();
    let out_parts = tempfile::tempdir().unwrap();
    let out_col = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let id = open_doc(
        &ws,
        dir.path(),
        "data.csv",
        "city,val\nMadrid,1\nmadrid,2\n../bad,3\nCON,4\n,5\nA/B,6\nA_B,7\n",
    );

    // By rows: 7 rows / 3 => 3, 3, 1
    let r_res = ws
        .export_split(
            id,
            SplitRequest {
                mode: "by_rows".into(),
                rows_per_file: Some(3),
                include_header: true,
                prefix: "part".into(),
                format: "csv".into(),
                ..Default::default()
            },
            out_rows.path(),
        )
        .unwrap();
    assert_eq!(r_res.files_created, 3);
    assert_eq!(r_res.files[0].rows, 3);
    assert_eq!(r_res.files[2].rows, 1);

    // By parts: 7 rows in 3 parts => 3, 2, 2
    let p_res = ws
        .export_split(
            id,
            SplitRequest {
                mode: "by_parts".into(),
                parts: Some(3),
                include_header: true,
                prefix: "eq".into(),
                format: "csv".into(),
                ..Default::default()
            },
            out_parts.path(),
        )
        .unwrap();
    assert_eq!(p_res.files_created, 3);
    assert_eq!(
        p_res.files.iter().map(|f| f.rows).collect::<Vec<_>>(),
        vec![3, 2, 2]
    );

    // By column: case-insensitive deduplication ("Madrid" vs "madrid"), traversal, CON, empty, "A/B" vs "A_B"
    let c_res = ws
        .export_split(
            id,
            SplitRequest {
                mode: "by_column".into(),
                column: Some(0),
                include_header: true,
                prefix: "grp".into(),
                format: "csv".into(),
                ..Default::default()
            },
            out_col.path(),
        )
        .unwrap();
    assert_eq!(c_res.files_created, 7);
    let lower_names: std::collections::HashSet<_> =
        c_res.files.iter().map(|f| f.name.to_lowercase()).collect();
    assert_eq!(lower_names.len(), 7);
    assert!(c_res.files.iter().all(|f| !f.name.contains('/') && !f.name.contains('\\')));

    // Overwrite=false must fail atomically without touching existing file.
    let existing = out_rows.path().join("part_01.csv");
    std::fs::write(&existing, "ORIGINAL").unwrap();
    let err = ws.export_split(
        id,
        SplitRequest {
            mode: "by_rows".into(),
            rows_per_file: Some(3),
            include_header: true,
            prefix: "part".into(),
            format: "csv".into(),
            overwrite: false,
            ..Default::default()
        },
        out_rows.path(),
    );
    assert!(err.is_err());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "ORIGINAL");

    // Symlink target must be rejected even with overwrite=true.
    #[cfg(unix)]
    {
        let sym_dir = tempfile::tempdir().unwrap();
        let victim = sym_dir.path().join("victim.csv");
        std::fs::write(&victim, "SAFE").unwrap();
        std::os::unix::fs::symlink(&victim, sym_dir.path().join("sym_01.csv")).unwrap();
        let err = ws.export_split(
            id,
            SplitRequest {
                mode: "by_rows".into(),
                rows_per_file: Some(3),
                include_header: true,
                prefix: "sym".into(),
                format: "csv".into(),
                overwrite: true,
                ..Default::default()
            },
            sym_dir.path(),
        );
        assert!(err.is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "SAFE");
        assert!(!sym_dir.path().join("sym_02.csv").exists());
    }

    // Filtered split honors active filter.
    ws.dispatch(Action::Query {
        id,
        query: Query {
            search: String::new(),
            case_sensitive: false,
            mode: "all".into(),
            groups: vec![Group {
                mode: "all".into(),
                rules: vec![Rule {
                    column: 0,
                    op: "exact".into(),
                    value: "Madrid".into(),
                    value2: String::new(),
                }],
            }],
        },
        sort: None,
        sorts: vec![],
    })
    .unwrap();
    let f_dir = tempfile::tempdir().unwrap();
    let f_res = ws
        .export_split(
            id,
            SplitRequest {
                mode: "by_rows".into(),
                rows_per_file: Some(10),
                filtered: true,
                include_header: true,
                prefix: "f".into(),
                format: "csv".into(),
                ..Default::default()
            },
            f_dir.path(),
        )
        .unwrap();
    assert_eq!(f_res.total_rows, 1);

    // > 500 distinct values in by_column must fail without writing any files.
    let big_csv = (0..505).map(|i| format!("v{i},1\n")).collect::<String>();
    let big_id = open_doc(&ws, dir.path(), "big.csv", &format!("k,n\n{big_csv}"));
    let empty_dir = tempfile::tempdir().unwrap();
    assert!(ws
        .export_split(
            big_id,
            SplitRequest {
                mode: "by_column".into(),
                column: Some(0),
                prefix: "b".into(),
                format: "csv".into(),
                ..Default::default()
            },
            empty_dir.path(),
        )
        .is_err());
    assert_eq!(std::fs::read_dir(empty_dir.path()).unwrap().count(), 0);
}

#[test]
fn robust_unmatched_large_right_group_does_not_abort_join() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let a = open_doc(&ws, dir.path(), "a.csv", "id,v\n1,left\n");
    let b = open_doc(
        &ws,
        dir.path(),
        "b.csv",
        &("id,v\n1,right\n".to_owned() + &"2,other\n".repeat(50_001)),
    );
    for kind in ["inner", "left"] {
        let options = JoinRequest {
            kind: kind.into(),
            left_keys: vec![0],
            right_keys: vec![0],
            ..Default::default()
        };
        let res = ws
            .dispatch(Action::JoinPreview {
                id: a,
                other: b,
                options,
            })
            .unwrap();
        assert_eq!(res["outputRows"], 1);
    }
}

#[test]
fn empty_join_keys_never_form_a_cartesian_product() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::default();
    let a = open_doc(&ws, dir.path(), "a.csv", "id,a\n,one\n ,two\n3,three\n");
    let b = open_doc(&ws, dir.path(), "b.csv", "id,b\n,one\n ,two\n3,three\n");
    let r = ws
        .dispatch(Action::JoinPreview {
            id: a,
            other: b,
            options: JoinRequest {
                kind: "inner".into(),
                left_keys: vec![0],
                right_keys: vec![0],
                case_sensitive: false,
                trim_keys: true,
                right_columns: None,
                suffix_b: "_B".into(),
                format: "csv".into(),
                bom: false,
            },
        })
        .unwrap();
    assert_eq!(r["matchedRows"], 1);
}
