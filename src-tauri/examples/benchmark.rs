use folio_csv::{
    engine::{Document, Format, Sort},
    filter::Query,
};
use std::{
    io::{BufWriter, Write},
    time::{Duration, Instant},
};
fn main() {
    let count: u64 = std::env::args()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(1_000_000);
    let f = tempfile::NamedTempFile::new().unwrap();
    {
        let mut out = BufWriter::with_capacity(256 * 1024, f.as_file());
        writeln!(out, "pedido;ciudad;cliente;fecha;importe;estado;nota").unwrap();
        for i in 0..count {
            let city = ["Madrid", "Vigo", "Málaga", "León", "Vitoria"][i as usize % 5];
            let state = ["Entregado", "Cancelado", "En tránsito"][i as usize % 3];
            writeln!(
                out,
                "{i};{city};Persona {i};2026-04-15;{},45;{state};\"Dato; fila {i}\"",
                i % 1000
            )
            .unwrap();
        }
    }
    let start = Instant::now();
    let d = Document::open(Some(f.path().to_owned()), Format::default()).unwrap();
    let first = d.page(0, 50, 0, 7).unwrap();
    assert_eq!(first[0].cells[0], "0");
    let preview = start.elapsed();
    while !d.status().ready {
        assert!(d.status().error.is_none());
        std::thread::sleep(Duration::from_millis(2));
    }
    let indexed = start.elapsed();
    assert_eq!(d.status().total, count);
    let t = Instant::now();
    assert_eq!(
        d.page(count - 50, 50, 0, 7).unwrap()[49].cells[0],
        (count - 1).to_string()
    );
    let tail = t.elapsed();
    let q:Query=serde_json::from_str(r#"{"groups":[{"rules":[{"column":1,"op":"eq","value":"Madrid"},{"column":4,"op":"gte","value":"500"}]},{"mode":"any","rules":[{"column":5,"op":"eq","value":"Entregado"},{"column":5,"op":"eq","value":"En tránsito"}]}]}"#).unwrap();
    let t = Instant::now();
    let s = d.query(q, None).unwrap();
    let filtered = t.elapsed();
    assert_eq!(
        s.count,
        (0..count)
            .filter(|i| i % 5 == 0 && i % 1000 >= 500 && i % 3 != 1)
            .count() as u64
    );
    println!(
        "{} rows, {} bytes, first 50 {:?}, indexed {:?}, last 50 {:?}, filtered {} in {:?}",
        count,
        d.info().size,
        preview,
        indexed,
        tail,
        s.count,
        filtered
    );
    if s.count > 0 {
        let row = d.page(s.count / 2, 1, 0, 1).unwrap()[0].id;
        let t = Instant::now();
        assert_eq!(d.edit(row, 1, "Lisboa".into()).unwrap().count, s.count - 1);
        let latency = t.elapsed();
        assert_eq!(d.history(false).unwrap().count, s.count);
        println!(
            "filtered edit {:?}, edit and undo {:?}",
            latency,
            t.elapsed()
        );
    }
    if std::env::args().any(|a| a == "sort") {
        let t = Instant::now();
        d.query(
            Query::default(),
            Some(Sort {
                column: 4,
                desc: true,
            }),
        )
        .unwrap();
        assert_eq!(d.page(0, 1, 0, 7).unwrap()[0].cells[4], "999,45");
        assert_eq!(d.page(count - 1, 1, 0, 7).unwrap()[0].cells[4], "0,45");
        println!("numeric sort {:?}", t.elapsed());
    }
}
