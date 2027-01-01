use folio_csv::{
    engine::{
        execute_sql, export_sql, list_sql_tables, Document, Format, SqlSource, SQL_UI_ROW_CAP,
    },
    workspace::{Action, Workspace},
};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn open_ready(path: &Path) -> Arc<Document> {
    let doc = Document::open(Some(path.to_path_buf()), Format::default()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !doc.status().ready {
        assert!(Instant::now() < deadline, "timeout waiting for index");
        std::thread::sleep(Duration::from_millis(5));
    }
    if let Some(err) = doc.status().error {
        panic!("index error: {err}");
    }
    doc
}

fn write_and_open(dir: &Path, name: &str, content: &str) -> (std::path::PathBuf, Arc<Document>) {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    let doc = open_ready(&path);
    (path, doc)
}

#[test]
fn sql_select_where_functions_group_having_order_limit() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(
        dir.path(),
        "ventas.csv",
        "id;ciudad;fecha;importe;nota\n\
1;Madrid;2025-01-10;10,50;VIP\n\
2;Madrid;2025-01-15;20,00;\n\
3;Vigo;2025-02-01;30,50;vip\n\
4;Sevilla;05/03/2025;5,00;Normal\n\
5;Madrid;2025-03-20;10,00;VIP\n\
6;Bilbao;2025-04-01;;Nuevo\n",
    );
    let src = [SqlSource {
        id: 1,
        name: "ventas.csv".into(),
        doc,
    }];

    let tables = list_sql_tables(&src);
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].alias, "ventas");
    assert_eq!(tables[0].rows, 6);

    // Spanish comma decimals, CASE WHEN, scalar functions, LIKE/ILIKE, IS NULL, BETWEEN, IN
    let res = execute_sql(
        &src,
        "SELECT id, UPPER(TRIM(ciudad)) AS c, COALESCE(nota, 'SIN_NOTA') AS n, \
         ROUND(importe * 2, 1) AS doble, \
         CASE WHEN importe >= 20 THEN 'ALTO' ELSE 'BAJO' END AS tramo, \
         SUBSTR('Árboles', 1, 3) AS sub, \
         YEAR(fecha) AS y, MONTH(fecha) AS m, DAY(fecha) AS d \
         FROM ventas \
         WHERE (ciudad IN ('Madrid', 'Sevilla') OR nota ILIKE 'vip') \
           AND (importe BETWEEN 5 AND 40 OR importe IS NULL) \
         ORDER BY id ASC",
    )
    .unwrap();
    assert_eq!(res.total_rows, 5);
    assert_eq!(res.rows[0], vec!["1", "MADRID", "VIP", "21", "BAJO", "Árb", "2025", "1", "10"]);
    assert_eq!(res.rows[1], vec!["2", "MADRID", "SIN_NOTA", "40", "ALTO", "Árb", "2025", "1", "15"]);
    assert_eq!(res.rows[3], vec!["4", "SEVILLA", "Normal", "10", "BAJO", "Árb", "2025", "3", "5"]);

    // DISTINCT preserves first occurrence order
    let dist = execute_sql(&src, "SELECT DISTINCT ciudad FROM ventas").unwrap();
    assert_eq!(
        dist.rows,
        vec![vec!["Madrid"], vec!["Vigo"], vec!["Sevilla"], vec!["Bilbao"]]
    );

    // GROUP BY + HAVING + COUNT(*) / COUNT(col) / COUNT(DISTINCT col) / SUM / AVG / MIN / MAX + alias ORDER BY
    let grp = execute_sql(
        &src,
        "SELECT ciudad, COUNT(*) AS n, COUNT(nota) AS con_nota, \
         COUNT(DISTINCT nota) AS d_nota, SUM(importe) AS suma, AVG(importe) AS media, \
         MIN(importe) AS minimo, MAX(importe) AS maximo \
         FROM ventas \
         GROUP BY ciudad \
         HAVING COUNT(*) >= 1 \
         ORDER BY suma DESC, 1 ASC",
    )
    .unwrap();
    // NULL suma sorts LAST in DESC? Wait: our cmp_vals_order puts NULL FIRST in DESC!
    // Verify exact ordering: Bilbao has NULL suma (first in DESC), Madrid=40.5, Vigo=30.5, Sevilla=5.
    assert_eq!(grp.rows[0][0], "Bilbao");
    assert_eq!(grp.rows[0][4], "");
    assert_eq!(grp.rows[1][0], "Madrid");
    assert_eq!(grp.rows[1][1], "3");
    assert_eq!(grp.rows[1][2], "2");
    assert_eq!(grp.rows[1][3], "1");
    assert_eq!(grp.rows[1][4], "40.5");
    assert_eq!(grp.rows[1][5], "13.5");
    assert_eq!(grp.rows[1][6], "10,00");
    assert_eq!(grp.rows[1][7], "20,00");

    // NULL sorts LAST in ASC
    let asc = execute_sql(&src, "SELECT id, importe FROM ventas ORDER BY importe ASC, id ASC").unwrap();
    assert_eq!(asc.rows.last().unwrap()[0], "6");
    assert_eq!(asc.rows.last().unwrap()[1], "");

    // LIMIT / OFFSET
    let page = execute_sql(&src, "SELECT id FROM ventas ORDER BY id ASC LIMIT 2 OFFSET 2").unwrap();
    assert_eq!(page.total_rows, 2);
    assert_eq!(page.rows, vec![vec!["3"], vec!["4"]]);
}

#[test]
fn sql_empty_table_aggregates() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(dir.path(), "vacia.csv", "id;val\n");
    let src = [SqlSource {
        id: 1,
        name: "vacia.csv".into(),
        doc,
    }];

    // Without GROUP BY -> 1 row with COUNT=0 and NULL SUM
    let no_grp = execute_sql(&src, "SELECT COUNT(*) AS n, SUM(val) AS s FROM vacia").unwrap();
    assert_eq!(no_grp.total_rows, 1);
    assert_eq!(no_grp.rows, vec![vec!["0", ""]]);

    // With GROUP BY -> 0 rows
    let with_grp = execute_sql(&src, "SELECT id, COUNT(*) FROM vacia GROUP BY id").unwrap();
    assert_eq!(with_grp.total_rows, 0);
    assert!(with_grp.rows.is_empty());
}

#[test]
fn sql_joins_and_unsaved_edits() {
    let dir = tempdir().unwrap();
    let (_, a) = write_and_open(
        dir.path(),
        "pedidos.csv",
        "id;cliente;total\n1;C1;100\n2;C2;50\n3;C9;25\n",
    );
    let (_, b) = write_and_open(
        dir.path(),
        "clientes.csv",
        "id;nombre\nC1;Ana\nC2;Luis\nC3;Eva\n",
    );
    // Unsaved edit on pedidos must be visible to SQL!
    a.edit(0, 2, "150".into()).unwrap();

    let sources = [
        SqlSource {
            id: 1,
            name: "pedidos.csv".into(),
            doc: a,
        },
        SqlSource {
            id: 2,
            name: "clientes.csv".into(),
            doc: b,
        },
    ];

    let inner = execute_sql(
        &sources,
        "SELECT p.id, c.nombre, p.total FROM pedidos p INNER JOIN clientes c ON p.cliente = c.id ORDER BY p.id ASC",
    )
    .unwrap();
    assert_eq!(inner.rows, vec![vec!["1", "Ana", "150"], vec!["2", "Luis", "50"]]);

    let left = execute_sql(
        &sources,
        "SELECT p.id, c.nombre FROM pedidos p LEFT JOIN clientes c ON p.cliente = c.id ORDER BY p.id ASC",
    )
    .unwrap();
    assert_eq!(left.rows, vec![vec!["1", "Ana"], vec!["2", "Luis"], vec!["3", ""]]);

    let right = execute_sql(
        &sources,
        "SELECT p.id, c.nombre FROM pedidos p RIGHT JOIN clientes c ON p.cliente = c.id ORDER BY c.nombre ASC",
    )
    .unwrap();
    assert_eq!(right.rows, vec![vec!["1", "Ana"], vec!["", "Eva"], vec!["2", "Luis"]]);

    let full = execute_sql(
        &sources,
        "SELECT p.id, c.nombre FROM pedidos p FULL OUTER JOIN clientes c ON p.cliente = c.id ORDER BY c.nombre ASC, p.id ASC",
    )
    .unwrap();
    assert_eq!(full.total_rows, 4);

    // Ambiguous unqualified column `id` must error clearly.
    let amb = execute_sql(
        &sources,
        "SELECT id FROM pedidos INNER JOIN clientes ON pedidos.cliente = clientes.id",
    )
    .unwrap_err();
    assert!(amb.contains("ambigua"), "unexpected error: {amb}");
}

#[test]
fn sql_adversarial_security_depth_like_and_truncation() {
    let dir = tempdir().unwrap();
    let (p_small, doc_small) = write_and_open(dir.path(), "small.csv", "id;txt\n1;hello\n");
    let src_small = [SqlSource {
        id: 1,
        name: "small.csv".into(),
        doc: doc_small,
    }];

    // Reject write / DDL statements and multiple statements
    for bad in [
        "INSERT INTO small VALUES (2, 'x')",
        "DELETE FROM small WHERE id = 1",
        "DROP TABLE small",
        "UPDATE small SET txt = 'x'",
        "CREATE TABLE x (a int)",
        "SELECT * FROM small; DROP TABLE small",
    ] {
        assert!(execute_sql(&src_small, bad).is_err(), "should reject: {bad}");
    }

    // Reject excessive nesting (> 64 parens) without stack overflow
    let deep = format!("SELECT {}1{} FROM small", "(".repeat(70), ")".repeat(70));
    let deep_err = execute_sql(&src_small, &deep).unwrap_err();
    assert!(deep_err.contains("profundidad"), "unexpected error: {deep_err}");

    // Pathological LIKE finishes quickly in O(n*m)
    let long_a = "a".repeat(200);
    let (_, doc_like) = write_and_open(dir.path(), "long.csv", &format!("txt\n{long_a}\n"));
    let t0 = Instant::now();
    let like_res = execute_sql(
        &[SqlSource {
            id: 1,
            name: "long.csv".into(),
            doc: doc_like,
        }],
        "SELECT txt FROM long WHERE txt LIKE '%a%a%a%a%a%a%a%a%a%a%b'",
    )
    .unwrap();
    assert_eq!(like_res.total_rows, 0);
    assert!(t0.elapsed() < Duration::from_secs(2), "LIKE took too long");

    // Workspace export rejects symlink and open source file
    let ws = Workspace::default();
    let open = ws
        .dispatch(Action::Open {
            path: Some(p_small.clone()),
            format: Format::default(),
            replace: None,
        })
        .unwrap();
    let doc_id = open["id"].as_u64().unwrap() as u32;
    assert!(ws
        .export_sql(Some(doc_id), "SELECT * FROM small", "csv", &p_small)
        .is_err());

    #[cfg(unix)]
    {
        let target = dir.path().join("target.csv");
        fs::write(&target, "keep").unwrap();
        let link = dir.path().join("link.csv");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = ws
            .export_sql(Some(doc_id), "SELECT * FROM small", "csv", &link)
            .unwrap_err();
        assert!(err.contains("simbólico"), "unexpected error: {err}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
    }

    // Truncation at SQL_UI_ROW_CAP (5,000) while export_sql writes 100%
    let mut big = String::from("id\n");
    for i in 1..=(SQL_UI_ROW_CAP + 123) {
        big.push_str(&format!("{i}\n"));
    }
    let (_, doc_big) = write_and_open(dir.path(), "big.csv", &big);
    let src_big = [SqlSource {
        id: 1,
        name: "big.csv".into(),
        doc: doc_big,
    }];
    let ui_res = execute_sql(&src_big, "SELECT id FROM big").unwrap();
    assert_eq!(ui_res.total_rows, (SQL_UI_ROW_CAP + 123) as u64);
    assert_eq!(ui_res.rows.len(), SQL_UI_ROW_CAP);
    assert!(ui_res.truncated);

    let out_csv = dir.path().join("full.csv");
    let written = export_sql(&src_big, "SELECT id FROM big", "csv", &out_csv).unwrap();
    assert_eq!(written, (SQL_UI_ROW_CAP + 123) as u64);
    let line_count = fs::read_to_string(&out_csv).unwrap().lines().count();
    assert_eq!(line_count, SQL_UI_ROW_CAP + 124); // header + all rows
}

#[test]
fn cli_all_subcommands_and_adversarial_checks() {
    let bin = env!("CARGO_BIN_EXE_folio-cli");
    let dir = tempdir().unwrap();

    // --version & usage exit code 2
    let ver = Command::new(bin).arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout)
        .contains(concat!("folio-cli ", env!("CARGO_PKG_VERSION"))));

    let bad = Command::new(bin).arg("no-existe").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));

    // Create > 300 rows file to exercise wait_ready in CLI
    let mut a_content = String::from("id;ciudad;importe\n");
    for i in 1..=320 {
        let city = if i % 2 == 0 { "Madrid" } else { "Vigo" };
        a_content.push_str(&format!("{i};{city};{}\n", i * 10));
    }
    let file_a = dir.path().join("a.csv");
    fs::write(&file_a, &a_content).unwrap();
    let file_b = dir.path().join("b.csv");
    fs::write(&file_b, "id;ciudad;importe\n1;Vigo;10\n2;Barcelona;20\n").unwrap();

    // info --json
    let info = Command::new(bin).args(["info", file_a.to_str().unwrap(), "--json"]).output().unwrap();
    assert!(info.status.success(), "{}", String::from_utf8_lossy(&info.stderr));
    let info_json: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(info_json["status"]["total"], 320);

    // sql stdout (single file) & file output (JOIN with --as)
    let sql_out = Command::new(bin)
        .args([
            "sql",
            "-i",
            file_a.to_str().unwrap(),
            "--as",
            "ventas",
            "-i",
            file_b.to_str().unwrap(),
            "--as",
            "ref",
            "--query",
            "SELECT ventas.id, ref.ciudad FROM ventas INNER JOIN ref ON ventas.id = ref.id ORDER BY ventas.id ASC",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(sql_out.status.success(), "{}", String::from_utf8_lossy(&sql_out.stderr));
    let sql_json: serde_json::Value = serde_json::from_slice(&sql_out.stdout).unwrap();
    assert_eq!(sql_json.as_array().unwrap().len(), 2);

    let sql_file = dir.path().join("sql_out.tsv");
    let sql_f = Command::new(bin)
        .args([
            "sql",
            "-i",
            file_a.to_str().unwrap(),
            "--query",
            "SELECT ciudad, COUNT(*) AS n FROM a GROUP BY ciudad ORDER BY ciudad ASC",
            "-o",
            sql_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(sql_f.status.success(), "{}", String::from_utf8_lossy(&sql_f.stderr));
    assert!(fs::read_to_string(&sql_file).unwrap().contains("Madrid\t160"));

    // diff --json
    let diff = Command::new(bin)
        .args([
            "diff",
            file_a.to_str().unwrap(),
            file_b.to_str().unwrap(),
            "--key",
            "id",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(diff.status.success(), "{}", String::from_utf8_lossy(&diff.stderr));
    let diff_json: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert_eq!(diff_json["rowsA"], 320);
    assert_eq!(diff_json["rowsB"], 2);
    assert_eq!(diff_json["modified"], 1);

    // audit --json
    let audit = Command::new(bin)
        .args(["audit", file_a.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(audit.status.success(), "{}", String::from_utf8_lossy(&audit.stderr));
    let audit_json: serde_json::Value = serde_json::from_slice(&audit.stdout).unwrap();
    assert_eq!(audit_json["totalRows"], 320);

    // recipe
    let recipe_path = dir.path().join("r.json");
    fs::write(
        &recipe_path,
        serde_json::to_string(&json!({
            "version": 1,
            "name": "CLI",
            "description": "",
            "steps": [{ "kind": "transform_column", "column": "ciudad", "op": "upper" }]
        }))
        .unwrap(),
    )
    .unwrap();
    let recipe_out = dir.path().join("rec_out.csv");
    let rec = Command::new(bin)
        .args([
            "recipe",
            recipe_path.to_str().unwrap(),
            file_b.to_str().unwrap(),
            "-o",
            recipe_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(rec.status.success(), "{}", String::from_utf8_lossy(&rec.stderr));
    assert!(fs::read_to_string(&recipe_out).unwrap().contains("BARCELONA"));

    // convert -> jsonl
    let conv_out = dir.path().join("b.jsonl");
    let conv = Command::new(bin)
        .args([
            "convert",
            file_b.to_str().unwrap(),
            "-o",
            conv_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(conv.status.success(), "{}", String::from_utf8_lossy(&conv.stderr));
    assert_eq!(fs::read_to_string(&conv_out).unwrap().lines().count(), 2);

    // split --rows
    let split_dir = dir.path().join("split_out");
    fs::create_dir(&split_dir).unwrap();
    let sp = Command::new(bin)
        .args([
            "split",
            file_a.to_str().unwrap(),
            "-d",
            split_dir.to_str().unwrap(),
            "--rows",
            "100",
        ])
        .output()
        .unwrap();
    assert!(sp.status.success(), "{}", String::from_utf8_lossy(&sp.stderr));
    let sp_json: serde_json::Value = serde_json::from_slice(&sp.stdout).unwrap();
    assert_eq!(sp_json["filesCreated"], 4);

    // Adversarial: refuse overwriting input file (exit code 1)
    let overwrite = Command::new(bin)
        .args([
            "convert",
            file_b.to_str().unwrap(),
            "-o",
            file_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(overwrite.status.code(), Some(1));

    // Adversarial: refuse symlink output (exit code 1)
    #[cfg(unix)]
    {
        let real_target = dir.path().join("real.csv");
        fs::write(&real_target, "intact").unwrap();
        let sym_out = dir.path().join("sym.csv");
        std::os::unix::fs::symlink(&real_target, &sym_out).unwrap();
        let sym_res = Command::new(bin)
            .args([
                "sql",
                "-i",
                file_b.to_str().unwrap(),
                "--query",
                "SELECT * FROM b",
                "-o",
                sym_out.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert_eq!(sym_res.status.code(), Some(1));
        assert_eq!(fs::read_to_string(&real_target).unwrap(), "intact");
    }
}

#[test]
fn sql_and_cli_audit_adversarial_regressions() {
    let dir = tempdir().unwrap();

    // 1. UTF-8 filenames where len - 3 lands inside a multi-byte char must not panic.
    let (_, doc_es) = write_and_open(dir.path(), "país2", "id;val\n1;10\n");
    let (_, doc_es2) = write_and_open(dir.path(), "españa.x", "id;val\n1;20\n");
    let t = list_sql_tables(&[
        SqlSource { id: 1, name: "país2".into(), doc: doc_es.clone() },
        SqlSource { id: 2, name: "españa.x".into(), doc: doc_es2.clone() },
    ]);
    assert_eq!(t[0].alias, "pa_s2");
    assert_eq!(t[1].alias, "espa_a");

    // 2. Flat left-deep operator chain > MAX_SQL_NODES rejected cleanly (no stack overflow).
    let flat_expr = vec!["1"; 1500].join("+");
    let src_es = [SqlSource { id: 1, name: "país2".into(), doc: doc_es }];
    assert!(execute_sql(&src_es, &format!("SELECT {flat_expr} FROM pa_s2")).is_err());

    // 3. Mixed numeric/text column ORDER BY uses strict total order (no sort_by panic).
    let (_, doc_mix) = write_and_open(dir.path(), "mix.csv", "v\n10\n2\n10a\n1\n2b\n");
    let src_mix = [SqlSource { id: 1, name: "mix.csv".into(), doc: doc_mix }];
    let sorted = execute_sql(&src_mix, "SELECT v FROM mix ORDER BY v ASC").unwrap();
    assert_eq!(sorted.total_rows, 5);

    // 4. 18-digit integer IDs preserve exact identity in DISTINCT / GROUP BY.
    let (_, doc_ids) = write_and_open(
        dir.path(),
        "ids.csv",
        "id\n9007199254740992\n9007199254740993\n",
    );
    let src_ids = [SqlSource { id: 1, name: "ids.csv".into(), doc: doc_ids }];
    let dist = execute_sql(&src_ids, "SELECT DISTINCT id FROM ids").unwrap();
    assert_eq!(dist.total_rows, 2);

    // 5. SELECT * with duplicate headers preserves distinct column values.
    let (_, doc_dup) = write_and_open(dir.path(), "dup.csv", "id,nombre,id\n1,Ana,999\n");
    let src_dup = [SqlSource { id: 1, name: "dup.csv".into(), doc: doc_dup }];
    let dup_res = execute_sql(&src_dup, "SELECT * FROM dup").unwrap();
    assert_eq!(dup_res.rows[0], vec!["1", "Ana", "999"]);

    // 6. ILIKE with uppercase ESCAPE, trailing escape rejection, and GROUP BY 1 ordinal.
    let (_, doc_lk) = write_and_open(dir.path(), "lk.csv", "txt\na%b\naXXb\n");
    let src_lk = [SqlSource { id: 1, name: "lk.csv".into(), doc: doc_lk }];
    let il = execute_sql(&src_lk, "SELECT txt FROM lk WHERE txt ILIKE 'aX%b' ESCAPE 'X'").unwrap();
    assert_eq!(il.rows, vec![vec!["a%b"]]);
    assert!(execute_sql(&src_lk, "SELECT txt FROM lk WHERE txt LIKE 'abc\\' ESCAPE '\\'").is_err());

    let (_, doc_gb) = write_and_open(dir.path(), "gb.csv", "cat;v\nA;1\nA;2\nB;3\n");
    let src_gb = [SqlSource { id: 1, name: "gb.csv".into(), doc: doc_gb }];
    let gb1 = execute_sql(&src_gb, "SELECT cat, SUM(v) AS s FROM gb GROUP BY 1 ORDER BY 1 ASC").unwrap();
    assert_eq!(gb1.rows, vec![vec!["A", "3"], vec!["B", "3"]]);
    assert!(execute_sql(&src_gb, "SELECT cat FROM gb ORDER BY 99").is_err());
    assert!(execute_sql(&src_gb, "SELECT COUNT(DISTINCT *) FROM gb").is_err());

    // 7. SQL 3VL: 5 BETWEEN 10 AND NULL is FALSE (so NOT BETWEEN is TRUE).
    let b3 = execute_sql(&src_gb, "SELECT 5 NOT BETWEEN 10 AND NULL AS ok FROM gb LIMIT 1").unwrap();
    assert_eq!(b3.rows[0], vec!["true"]);

    // 8. CLI bare relative output (-o salida.csv), rejecting .parquet output (exit 2), and trailing-slash symlink dir.
    let bin = env!("CARGO_BIN_EXE_folio-cli");
    let inp = dir.path().join("in.csv");
    fs::write(&inp, "a;b\n1;2\n").unwrap();

    let rel_ok = Command::new(bin)
        .current_dir(dir.path())
        .args(["convert", inp.to_str().unwrap(), "-o", "salida.csv"])
        .output()
        .unwrap();
    assert!(rel_ok.status.success(), "{}", String::from_utf8_lossy(&rel_ok.stderr));
    assert!(dir.path().join("salida.csv").is_file());

    let bad_ext = Command::new(bin)
        .args([
            "convert",
            inp.to_str().unwrap(),
            "-o",
            dir.path().join("out.parquet").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_ext.status.code(), Some(2));

    let sub_help = Command::new(bin).args(["sql", "--help"]).output().unwrap();
    assert!(sub_help.status.success());

    #[cfg(unix)]
    {
        let real_dir = dir.path().join("real_dir");
        fs::create_dir(&real_dir).unwrap();
        let sym_dir = dir.path().join("sym_dir");
        std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
        let sym_with_slash = format!("{}/", sym_dir.display());
        let sp = Command::new(bin)
            .args(["split", inp.to_str().unwrap(), "-d", &sym_with_slash, "--rows", "1"])
            .output()
            .unwrap();
        assert_eq!(sp.status.code(), Some(1));
    }
}

#[test]
fn integrity_sql_aliases_do_not_replace_input_columns_or_literals() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(dir.path(), "t.csv", "code,Total\na,0\nb,20\nb,21\n");
    let src = [SqlSource {
        id: 1,
        name: "t.csv".into(),
        doc,
    }];
    let query = |q| execute_sql(&src, q);
    assert_eq!(
        query("SELECT code, 'code', COUNT(*) FROM t GROUP BY code ORDER BY code")
            .unwrap()
            .rows,
        [vec!["a", "code", "1"], vec!["b", "code", "2"]]
    );
    assert_eq!(
        query("SELECT SUM(Total) AS Total FROM t HAVING SUM(Total) > 0 ORDER BY SUM(Total)")
            .unwrap()
            .rows,
        [vec!["41"]]
    );
    assert_eq!(
        query("SELECT code AS k, SUM(Total) AS s FROM t GROUP BY k HAVING s > 0 ORDER BY s")
            .unwrap()
            .rows,
        [vec!["b", "41"]]
    );
    assert_eq!(
        query("SELECT 'x' AS code, COUNT(*) FROM t GROUP BY code ORDER BY 2")
            .unwrap()
            .rows,
        [vec!["x", "1"], vec!["x", "2"]]
    );
    assert!(query("SELECT code AS k, Total AS K FROM t ORDER BY k").is_err());
    assert!(query("SELECT code AS k, Total AS K FROM t GROUP BY k").is_err());
    assert!(query("SELECT SUM(SUM(Total)) FROM t").is_err());
}

#[test]
fn integrity_sql_hash_join_matches_nested_loop_for_mixed_keys() {
    let dir = tempdir().unwrap();
    let (_, a) = write_and_open(dir.path(), "a.csv", "id,k\n1,x\n0,y\n0.5,x\n,missing\n");
    let (_, b) = write_and_open(
        dir.path(),
        "b.csv",
        "id,k\n01,x\n+1,x\n1e0,x\n.5,x\ntrue,x\n0,y\n1,y\n,missing\n",
    );
    let src = [
        SqlSource {
            id: 1,
            name: "a.csv".into(),
            doc: a,
        },
        SqlSource {
            id: 2,
            name: "b.csv".into(),
            doc: b,
        },
    ];
    let query = |q: &str| execute_sql(&src, q);
    assert!(query("SELECT a.id,b.id FROM a LEFT JOIN b ON a.id=b.id ORDER BY id").is_err());
    for pred in [
        "a.id + 0 = b.id",
        "a.id = b.id",
        "(a.id = 1) = b.id",
        "(a.id = 1) = b.id + 0",
        "b.id = a.id + 0 AND a.k = b.k",
    ] {
        for kind in ["INNER", "LEFT", "RIGHT", "FULL"] {
            let sql = format!("SELECT a.id, b.id, a.k, b.k FROM a {kind} JOIN b ON {pred}");
            let hash = query(&sql).unwrap().rows;
            let nested = query(&format!("{sql} OR 1 = 0")).unwrap().rows;
            assert_eq!(hash, nested, "{sql}");
        }
    }
    assert_eq!(
        query("SELECT b.id FROM a JOIN b ON a.id + 0 = b.id AND a.k = b.k")
            .unwrap()
            .rows,
        // The leading-zero identifier "01" is distinct from numeric 1.
        [vec!["+1"], vec!["1e0"], vec!["0"], vec![".5"]]
    );
}

#[test]
fn integrity_cli_filter_keep_writes_exact_survivors() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("input.csv");
    let recipe = dir.path().join("filter.json");
    let output = dir.path().join("result.csv");
    let original = "Nombre,Total\nLuis,0\nAna,20\nMarta,21\n";
    fs::write(&input, original).unwrap();
    fs::write(
        &recipe,
        json!({"steps": [
            {"kind":"filter_keep","column":"Total","op":"gt","value":"0"}
        ]})
        .to_string(),
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_folio-cli"))
        .arg("recipe")
        .arg(recipe)
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(fs::read_to_string(input).unwrap(), original);
    assert_eq!(
        fs::read_to_string(output)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["Nombre,Total", "Ana,20", "Marta,21"]
    );
}

#[test]
fn accuracy_sql_mixed_comparisons_preserve_unknown_only_for_null() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(dir.path(), "t.csv", "code,k\nabc,1\n10,2\n20,3\n,4\n");
    let src = [SqlSource {
        id: 1,
        name: "t.csv".into(),
        doc,
    }];
    let query = |q| execute_sql(&src, q).unwrap().rows;
    assert_eq!(
        query("SELECT code FROM t WHERE code != 10"),
        [vec!["abc"], vec!["20"]]
    );
    assert_eq!(
        query("SELECT code FROM t WHERE 10 <> code"),
        [vec!["abc"], vec!["20"]]
    );
    assert_eq!(
        query("SELECT code FROM t WHERE code NOT IN (10,20)"),
        [vec!["abc"]]
    );
    assert_eq!(query("SELECT code FROM t WHERE code > 20"), [vec!["abc"]]);
    assert!(query("SELECT code FROM t WHERE code NOT IN (10,20,NULL)").is_empty());
    assert_eq!(
        query("SELECT k FROM t WHERE (code = 10) IS NULL"),
        [vec!["4"]]
    );
    assert_eq!(
        query("SELECT NULL IN (), NULL NOT IN () FROM t LIMIT 1"),
        [vec!["false", "true"]]
    );
}

#[test]
fn accuracy_sql_dates_and_scalar_edge_cases() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(
        dir.path(),
        "t.csv",
        "d,k\n 2025-01-10 ,a\n2025-01-10,b\n2024-12-31,c\n",
    );
    let src = [SqlSource {
        id: 1,
        name: "t.csv".into(),
        doc,
    }];
    let query = |q| execute_sql(&src, q).unwrap().rows;
    assert_eq!(
        query("SELECT k FROM t WHERE d = '10/01/2025' ORDER BY k"),
        [vec!["a"], vec!["b"]]
    );
    assert_eq!(
        query("SELECT COUNT(*) FROM t GROUP BY d ORDER BY d"),
        [vec!["1"], vec!["2"]]
    );
    assert_eq!(
        query("SELECT k FROM t ORDER BY d,k"),
        [vec!["c"], vec!["a"], vec!["b"]]
    );
    assert_eq!(query("SELECT SUBSTR('abcdef',0), SUBSTR('abcdef',0,3), REPLACE('abc','','X'), (NULL || 'a') IS NULL, ('a' || NULL) IS NULL FROM t LIMIT 1"),
        [vec!["abcdef","ab","abc","true","true"]]);
}

#[cfg(unix)]
#[test]
fn robust_destinations_check_all_ancestors_and_allow_system_temp() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let input = dir.path().join("data.csv");
    fs::write(&input, "id,v\n1,ok\n").unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(real.join("sub")).unwrap();
    let alias = dir.path().join("link");
    symlink(&real, &alias).unwrap();
    let dest = alias.join("sub/out.csv");
    let convert = |output: &Path| {
        Command::new(env!("CARGO_BIN_EXE_folio-cli"))
            .arg("convert")
            .arg(&input)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap()
    };
    assert!(!convert(&dest).status.success());
    assert!(!dest.exists());
    let ws = Workspace::default();
    assert!(ws
        .export_svg("<svg/>", &alias.join("sub/chart.svg"))
        .is_err());
    let hard = dir.path().join("hard.csv");
    fs::hard_link(&input, &hard).unwrap();
    assert!(!convert(&hard).status.success());
    let system = tempfile::Builder::new()
        .suffix(".csv")
        .tempfile_in("/tmp")
        .unwrap();
    assert!(convert(system.path()).status.success());
    assert_eq!(fs::read_to_string(system.path()).unwrap(), "id,v\n1,ok\n");
    assert_eq!(fs::read_to_string(input).unwrap(), "id,v\n1,ok\n");
}

#[test]
fn io4_cli_csv_and_unicode_split() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("datos.tsv");
    fs::write(&input, "REGIÓN\tvalor\nSur\ta,b\n").unwrap();
    let output = dir.path().join("out.csv");
    let bin = env!("CARGO_BIN_EXE_folio-cli");
    assert!(Command::new(bin)
        .arg("convert")
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .status()
        .unwrap()
        .success());
    assert_eq!(
        fs::read_to_string(output).unwrap(),
        "REGIÓN,valor\nSur,\"a,b\"\n"
    );
    assert!(Command::new(bin)
        .arg("split")
        .arg(&input)
        .arg("-d")
        .arg(dir.path())
        .args(["--column", "región"])
        .status()
        .unwrap()
        .success());
}

#[test]
fn io4_recipe_batch_and_interactive_save_separators() {
    use folio_csv::engine::{save_recipe, BatchOptions, Recipe, RecipeStep};
    let dir = tempdir().unwrap();
    let input = dir.path().join("datos.tsv");
    let raw = "id\tvalor\n1\ta,b\n";
    fs::write(&input, raw).unwrap();
    let saved = dir.path().join("save.csv");
    open_ready(&input).save(&saved, false).unwrap();
    assert_eq!(fs::read_to_string(saved).unwrap(), raw);
    let recipe = Recipe {
        steps: vec![RecipeStep::TransformColumn {
            column: "valor".into(),
            op: "upper".into(),
        }],
        ..Default::default()
    };
    let recipe_path = dir.path().join("recipe.json");
    save_recipe(&recipe, &recipe_path).unwrap();
    let output = dir.path().join("converted.csv");
    let expected = "id,valor\n1,\"A,B\"\n";
    assert!(Command::new(env!("CARGO_BIN_EXE_folio-cli"))
        .arg("recipe")
        .arg(recipe_path)
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read_to_string(output).unwrap(), expected);
    let report = Workspace::default()
        .run_recipe_batch(
            &[input],
            dir.path(),
            &recipe,
            &BatchOptions {
                suffix: "_ok".into(),
                format: "csv".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report.succeeded, 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("datos_ok.csv")).unwrap(),
        expected
    );
}

#[test]
fn edge6_scalar_validation_is_independent_of_rows_and_branches() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(dir.path(), "t.csv", "id,v\n1,a\n");
    let src = [SqlSource {
        id: 1,
        name: "t.csv".into(),
        doc,
    }];
    for (sql, name) in [
        ("SELECT typo(v) FROM t WHERE id = 0", "TYPO"),
        ("SELECT v FROM t ORDER BY typo(v) LIMIT 0", "TYPO"),
        ("SELECT IF(TRUE, v, typo(v)) FROM t", "TYPO"),
        ("SELECT LOWER(v, v) FROM t WHERE id = 0", "LOWER"),
        ("SELECT COALESCE() FROM t WHERE id = 0", "COALESCE"),
        ("SELECT SUBSTR(v) FROM t WHERE id = 0", "SUBSTR"),
    ] {
        let error = execute_sql(&src, sql).expect_err(sql);
        assert!(error.contains(name), "{sql}: {error}");
    }
    let empty = execute_sql(&src, "SELECT UPPER(v), ROUND(id, 1) FROM t WHERE id = 0").unwrap();
    assert!(empty.rows.is_empty());
    let (_, doc) = write_and_open(dir.path(), "empty.csv", "id,v\n");
    let empty_src = [SqlSource {
        id: 2,
        name: "empty.csv".into(),
        doc,
    }];
    assert!(execute_sql(&empty_src, "SELECT typo(v) FROM empty")
        .unwrap_err()
        .contains("TYPO"));
}

#[test]
fn sql_decimal_sum_avg_and_distinct_preserve_small_differences() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(
        dir.path(),
        "decimales.csv",
        "Ciudad;Importe\nMadrid;0,10\nMadrid;0,20\nVigo;-0,10\nVigo;0,100001\nVacia;\n",
    );
    let src = [SqlSource { id: 1, name: "decimales.csv".into(), doc }];
    let result = execute_sql(
        &src,
        "SELECT Ciudad, SUM(Importe), AVG(Importe), SUM(DISTINCT Importe) \
         FROM decimales GROUP BY Ciudad ORDER BY Ciudad",
    ).unwrap();
    assert_eq!(result.rows[0], ["Madrid", "0.3", "0.15", "0.3"]);
    assert_eq!(result.rows[1], ["Vacia", "", "", ""]);
    assert_eq!(result.rows[2], ["Vigo", "0.000001", "0.0000005", "0.000001"]);
}

#[test]
fn cli_diff_disambiguates_arrow_labels_and_respects_csv_tsv() {
    let dir = tempdir().unwrap();
    let a = dir.path().join("auto0.csv");
    let b = dir.path().join("auto1.csv");
    fs::write(&a, "ID;Valor;Valor → Valor (columna 2)\nP1;10;20\n").unwrap();
    fs::write(&b, "ID;Valor;Valor;Valor → Valor (columna 2)\nP1;11;0;21\n").unwrap();

    let out_csv = dir.path().join("out.csv");
    // Pre-populate output file to verify safe overwrite of an existing real file.
    fs::write(&out_csv, "contenido previo\n").unwrap();
    let out_tsv = dir.path().join("out.tsv");
    let bin = env!("CARGO_BIN_EXE_folio-cli");

    let run_csv = Command::new(bin)
        .args([
            "diff",
            a.to_str().unwrap(),
            b.to_str().unwrap(),
            "--key",
            "ID",
            "-o",
            out_csv.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        run_csv.status.success(),
        "{}",
        String::from_utf8_lossy(&run_csv.stderr)
    );
    let expected = vec![
        vec!["Modificada", "P1", "Valor (columna 2) → Valor (columna 2)", "10", "11"],
        vec!["Modificada", "P1", "Valor → Valor (columna 2)", "20", "21"],
    ];
    let read_rows = |path: &std::path::Path, sep: u8| -> Vec<Vec<String>> {
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(sep)
            .from_path(path)
            .unwrap();
        assert_eq!(
            rdr.headers().unwrap().iter().collect::<Vec<_>>(),
            vec!["Tipo", "Clave", "Columna", "Antes", "Después"]
        );
        rdr.records()
            .map(|r| r.unwrap().iter().map(str::to_owned).collect())
            .collect()
    };
    let csv_text = fs::read_to_string(&out_csv).unwrap();
    assert!(csv_text.starts_with("Tipo,Clave,Columna,Antes,Después"), "{csv_text}");
    assert_eq!(read_rows(&out_csv, b','), expected);

    let run_tsv = Command::new(bin)
        .args([
            "diff",
            a.to_str().unwrap(),
            b.to_str().unwrap(),
            "--key",
            "ID",
            "-o",
            out_tsv.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        run_tsv.status.success(),
        "{}",
        String::from_utf8_lossy(&run_tsv.stderr)
    );
    let tsv_text = fs::read_to_string(&out_tsv).unwrap();
    assert!(tsv_text.starts_with("Tipo\tClave\tColumna\tAntes\tDespués"), "{tsv_text}");
    assert_eq!(read_rows(&out_tsv, b'\t'), expected);

    // Adversarial: symlink destination must be rejected and target left untouched.
    #[cfg(unix)]
    {
        let target = dir.path().join("protected.csv");
        fs::write(&target, "NO_TOCAR\n").unwrap();
        let sym = dir.path().join("link.csv");
        std::os::unix::fs::symlink(&target, &sym).unwrap();
        let run_sym = Command::new(bin)
            .args([
                "diff",
                a.to_str().unwrap(),
                b.to_str().unwrap(),
                "--key",
                "ID",
                "-o",
                sym.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(!run_sym.status.success());
        assert_eq!(fs::read_to_string(&target).unwrap(), "NO_TOCAR\n");
    }
}

#[test]
fn cli_diff_autodetects_multiline_and_supports_explicit_separators() {
    let dir = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_folio-cli");

    // 1. Codex audit219 notas0/1 and multi0/1 with auto-detection, --key ID, CSV and TSV outputs.
    let n0 = dir.path().join("notas0.csv");
    let n1 = dir.path().join("notas1.csv");
    let mut s0 = String::from("ID;Notas;Precio\n");
    let mut s1 = String::from("ID;Notas;Precio\n");
    for j in 1..=10 {
        let note = "Entrega pendiente\nCliente avisado\nRevisar mañana";
        s0.push_str(&format!("{j};\"{note}\";{}\n", if j == 1 { 25 } else { 10 }));
        s1.push_str(&format!("{j};\"{note}\";{}\n", if j == 1 { 26 } else { 10 }));
    }
    fs::write(&n0, &s0).unwrap();
    fs::write(&n1, &s1).unwrap();
    let out_json = Command::new(bin)
        .args(["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--key", "ID", "--json"])
        .output()
        .unwrap();
    assert!(out_json.status.success(), "{}", String::from_utf8_lossy(&out_json.stderr));
    let val: serde_json::Value = serde_json::from_slice(&out_json.stdout).unwrap();
    assert_eq!(val["rowsA"], 10);
    assert_eq!(val["rowsB"], 10);
    assert_eq!(val["modified"], 1);
    assert_eq!(val["unchanged"], 9);

    let m0 = dir.path().join("multi0.csv");
    let m1 = dir.path().join("multi1.csv");
    fs::write(
        &m0,
        "ID;\"A\nB\";\"A\nB → A\nB (columna 2)\";\"A\nB (columna 2) → A\nB (columna 2)\"\nP1;0;1;2\n",
    )
    .unwrap();
    fs::write(
        &m1,
        "ID;\"A\nB\";\"A\nB\";\"A\nB → A\nB (columna 2)\";\"A\nB (columna 2) → A\nB (columna 2)\"\nP1;100;999;101;102\n",
    )
    .unwrap();
    let m_csv = dir.path().join("multi.csv");
    let m_tsv = dir.path().join("multi.tsv");
    for (out, delim) in [(&m_csv, b','), (&m_tsv, b'\t')] {
        let run = Command::new(bin)
            .args([
                "diff",
                m0.to_str().unwrap(),
                m1.to_str().unwrap(),
                "--key",
                "ID",
                "--json",
                "-o",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        let mv: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        assert_eq!((mv["rowsA"].as_u64(), mv["rowsB"].as_u64(), mv["added"].as_u64(), mv["modified"].as_u64()), (Some(1), Some(1), Some(0), Some(1)));
        let mut rdr = csv::ReaderBuilder::new().delimiter(delim).from_path(out).unwrap();
        let rows: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0][2].contains('\n'), "expected multiline header preserved: {:?}", rows[0]);
        let uniq: std::collections::HashSet<&str> = rows.iter().map(|r| &r[2]).collect();
        assert_eq!(uniq.len(), 3);
    }

    // 2. Explicit --separator, --separator-a / --separator-b (heterogeneous, \t, ||).
    let ha = dir.path().join("het_a.csv");
    let hb = dir.path().join("het_b.csv");
    fs::write(&ha, "ID;Valor;Nota\n1;10;\"a\nb\"\n2;20;ok\n").unwrap();
    fs::write(&hb, "ID,Valor,Nota\n1,11,\"a\nb\"\n2,20,ok\n").unwrap();
    let run_het = Command::new(bin)
        .args([
            "diff",
            ha.to_str().unwrap(),
            hb.to_str().unwrap(),
            "--key",
            "ID",
            "--separator-a",
            ";",
            "--separator-b",
            ",",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(run_het.status.success(), "{}", String::from_utf8_lossy(&run_het.stderr));
    let hv: serde_json::Value = serde_json::from_slice(&run_het.stdout).unwrap();
    assert_eq!((hv["modified"].as_u64(), hv["unchanged"].as_u64()), (Some(1), Some(1)));

    let ta = dir.path().join("tab_a.tsv");
    let tb = dir.path().join("pipe_b.dat");
    fs::write(&ta, "ID\tValor\n1\t10\n").unwrap();
    fs::write(&tb, "ID||Valor\n1||11\n").unwrap();
    let run_tab = Command::new(bin)
        .args([
            "diff",
            ta.to_str().unwrap(),
            tb.to_str().unwrap(),
            "--key",
            "ID",
            "--separator-a",
            "\\t",
            "--separator-b",
            "||",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(run_tab.status.success(), "{}", String::from_utf8_lossy(&run_tab.stderr));
    let tv: serde_json::Value = serde_json::from_slice(&run_tab.stdout).unwrap();
    assert_eq!(tv["modified"], 1);

    // Same separator flag (--separator).
    let run_same = Command::new(bin)
        .args(["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", ";", "--key", "ID", "--json"])
        .output()
        .unwrap();
    assert!(run_same.status.success());

    // 3. Conflicts, duplicates, invalid separators (must exit 2) and overwrite protection.
    for bad_args in [
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", ";", "--separator-a", ";"],
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", ";", "--separator-b", ";"],
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", ";", "--separator", ","],
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", ""],
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", "\""],
        vec!["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "--separator", "a\nb"],
    ] {
        let r = Command::new(bin).args(&bad_args).output().unwrap();
        assert_eq!(r.status.code(), Some(2), "expected exit 2 for {bad_args:?}: {}", String::from_utf8_lossy(&r.stderr));
    }
    let overwrite = Command::new(bin)
        .args(["diff", n0.to_str().unwrap(), n1.to_str().unwrap(), "-o", n0.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!overwrite.status.success());
    assert_eq!(fs::read_to_string(&n0).unwrap(), s0);
}

#[test]
fn sql_ids_utc_and_cli_extension_guard() {
    let dir = tempdir().unwrap();
    let (path,doc)=write_and_open(dir.path(),"ids.csv","id,code,d\n9007199254740992,001,2024-03-01T00:30:00+02:00\n9007199254740993,1,2024-03-02\n");
    let src = [SqlSource {
        id: 1,
        name: "ids.csv".into(),
        doc,
    }];
    assert_eq!(
        execute_sql(&src, "SELECT code FROM ids WHERE id = 9007199254740993")
            .unwrap()
            .rows,
        [vec!["1"]]
    );
    assert_eq!(
        execute_sql(&src, "SELECT id FROM ids WHERE code = 1")
            .unwrap()
            .rows,
        [vec!["9007199254740993"]]
    );
    assert_eq!(
        execute_sql(
            &src,
            "SELECT MONTH(d), DAY(d) FROM ids WHERE d < '2024-03-01T00:00:00Z'"
        )
        .unwrap()
        .rows,
        [vec!["2", "29"]]
    );
    let out = dir.path().join("invalid.txt");
    assert!(!Command::new(env!("CARGO_BIN_EXE_folio-cli"))
        .arg("diff")
        .arg(&path)
        .arg(&path)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!out.exists());
}

#[test]
fn signed_integer_decimal_order_and_distinct_text() {
    let dir = tempdir().unwrap();
    let (_, doc) = write_and_open(dir.path(), "nums.csv",
        "id,v,d\n-9007199254740992,1,3.141592653589793238\n-9007199254740993,1.0,1000\n3, 1 ,2\n");
    let src = [SqlSource { id: 1, name: "nums.csv".into(), doc }];
    let query = |sql| execute_sql(&src, sql).unwrap().rows;
    assert_eq!(query("SELECT id FROM nums WHERE id = -9007199254740993"), [vec!["-9007199254740993"]]);
    assert_eq!(query("SELECT d FROM nums WHERE d > 999"), [vec!["1000"]]);
    assert_eq!(query("SELECT DISTINCT v FROM nums").len(), 3);
    assert_eq!(query("SELECT COUNT(DISTINCT v) FROM nums"), [vec!["3"]]);
}
