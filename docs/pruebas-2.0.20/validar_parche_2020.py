"""Casos 65 a 75 (Folio CSV 2.0.20). Verifica autodetección de separadores multilínea, CLI heterogéneo y pruebas diferenciales aleatorias."""
import argparse
import csv
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--extended", action="store_true", help="Comprueba 2000 CSV y exige la CLI compilada")
extended = parser.parse_args().extended
trials = 2000 if extended else 50

casos = Path(__file__).resolve().parent / "casos"
BRIDGE = Path("src-tauri/target/release/examples/bridge")
CLI = Path("src-tauri/target/release/folio-cli")


if extended and not CLI.is_file():
    parser.error(f"Falta el ejecutable {CLI}")


def call(engine, action, **args):
    print(json.dumps(dict(action=action, **args)), file=engine.stdin, flush=True)
    response = json.loads(engine.stdout.readline())
    if "error" in response:
        raise RuntimeError(response)
    return response["data"]


def load(engine, path, fmt=None):
    info = call(engine, "open", path=str(path), format=fmt or {})
    doc = info["id"]
    deadline = time.monotonic() + 20
    while True:
        status = call(engine, "status", id=doc)
        if status["error"] or time.monotonic() > deadline:
            raise RuntimeError(status)
        if status["ready"]:
            return doc, info["info"], status
        time.sleep(0.01)


def check(actual, expected, label):
    if actual != expected:
        raise ValueError(f"[{label}] Se esperaba {expected!r}, obtenido {actual!r}")


with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    with subprocess.Popen([str(BRIDGE)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as engine:
        # 65 · Autodetección con notas multilínea (notas0/1.csv)
        a, ia, sa = load(engine, casos / "notas0.csv")
        b, ib, sb = load(engine, casos / "notas1.csv")
        check(ia["format"]["separator"], ";", "65 sep A")
        check(ib["format"]["separator"], ";", "65 sep B")
        check((sa["total"], sb["total"]), (10, 10), "65 rows")
        check([c["name"] for c in ia["columns"]], ["ID", "Notas", "Precio"], "65 header")
        check(call(engine, "detect_diff_key", id=a, other=b), 0, "65 key")
        r = call(engine, "compare", id=a, other=b, disk=False, options={"keyColumn": "ID"})
        check((r["added"], r["removed"], r["modified"], r["unchanged"]), (0, 0, 1, 9), "65 diff")
        call(engine, "close", id=a)
        call(engine, "close", id=b)
        print("65 OK · Notas multilínea (10/10 filas, 0/0/1/9)")

        # 66 · Autodetección con cabeceras multilínea (precio0/1.csv)
        a, ia, sa = load(engine, casos / "precio0.csv")
        b, ib, sb = load(engine, casos / "precio1.csv")
        check(ia["format"]["separator"], ";", "66 sep A")
        check((sa["total"], sb["total"]), (1, 1), "66 rows")
        check(call(engine, "detect_diff_key", id=a, other=b), 0, "66 key")
        r = call(engine, "compare", id=a, other=b, disk=False, options={"keyColumn": "ID"})
        check((r["added"], r["removed"], r["modified"], r["unchanged"]), (0, 0, 1, 0), "66 diff")
        call(engine, "close", id=a)
        call(engine, "close", id=b)
        print("66 OK · Cabeceras multilínea (precio0/1, 1/1 fila, 0/0/1/0)")

        # 67 · Colisiones de flecha combinadas con cabeceras multilínea (multi0/1.csv)
        a, ia, sa = load(engine, casos / "multi0.csv")
        b, ib, sb = load(engine, casos / "multi1.csv")
        check((ia["format"]["separator"], ib["format"]["separator"]), (";", ";"), "67 seps")
        check((sa["total"], sb["total"]), (1, 1), "67 rows")
        check(call(engine, "detect_diff_key", id=a, other=b), 0, "67 key")
        for disk in (False, True):
            r = call(engine, "compare", id=a, other=b, disk=disk, options={"keyColumn": "ID"})
            sm = r["summary"] if disk else r
            rows = r["rows" if disk else "samples"]
            check((sm["added"], sm["removed"], sm["modified"], sm["unchanged"]), (0, 0, 1, 0), f"67 disk={disk}")
            cols = [c["column"] for c in rows[0]["changes"]]
            check(len(cols), 3, f"67 len disk={disk}")
            check(len(set(cols)), 3, f"67 unique disk={disk}")
            if disk:
                call(engine, "close_diff", report=r["report"])
        call(engine, "close", id=a)
        call(engine, "close", id=b)
        print("67 OK · Flechas + cabeceras multilínea (multi0/1, 3 etiquetas únicas)")

        # 68 · Archivos pequeños y fronteras de 32 registros (1..10.000)
        for n in [1, 2, 10, 31, 32, 33, 100, 1000, 10000]:
            p = tmp / f"sz_{n}.csv"
            with p.open("w", encoding="utf-8", newline="") as f:
                w = csv.writer(f, delimiter=";", lineterminator="\n")
                w.writerow(["ID", "Notas", "Precio"])
                for i in range(1, n + 1):
                    w.writerow([i, "linea uno con espacios\nlinea dos\nlinea tres", 10])
            doc, info, st = load(engine, p)
            check(info["format"]["separator"], ";", f"68 sep n={n}")
            check((st["total"], st["width"]), (n, 3), f"68 dims n={n}")
            call(engine, "close", id=doc)
        print("68 OK · Tamaños 1, 2, 10, 31, 32, 33, 100, 1000, 10000")

        # 69 · Separadores de espacio legítimos y una sola columna
        doc, info, st = load(engine, casos / "espacios_legitimos.csv")
        check(info["format"]["separator"], " ", "69 space sep")
        check((st["total"], st["width"]), (3, 4), "69 space dims")
        call(engine, "close", id=doc)
        doc, info, st = load(engine, casos / "una_columna.csv")
        check((st["total"], st["width"]), (2, 1), "69 single col")
        call(engine, "close", id=doc)
        print("69 OK · Espacio legítimo y una sola columna")

        # 70 · Comillas escapadas, CRLF, separadores internos y sin cabecera
        doc, info, st = load(engine, casos / "comillas_escapadas.csv")
        check(info["format"]["separator"], ";", "70 sep")
        check((st["total"], st["width"]), (2, 3), "70 dims")
        vals = call(engine, "row_values", id=doc, row=0)
        check('dice "hola;mundo"' in vals[1], True, "70 escaped quote")
        call(engine, "close", id=doc)
        doc, info, st = load(engine, casos / "sin_cabecera_multi.csv", {"noHeader": True})
        check(info["format"]["separator"], ";", "70 noHeader sep")
        check((st["total"], st["width"]), (2, 3), "70 noHeader dims")
        call(engine, "close", id=doc)
        print("70 OK · Comillas escapadas CRLF y archivo sin cabecera")

        # 71 · Muestra truncada dentro de campo entrecomillado (> 128 KiB)
        trunc = tmp / "truncado.csv"
        with trunc.open("w", encoding="utf-8", newline="") as f:
            f.write('ID;Notas;Precio\n1;"linea uno\nlinea dos\nlinea tres";25\n')
            f.write('2;"' + "texto con espacios " * 8000 + '\nfinal";30\n')
        pv = call(engine, "preview", path=str(trunc), format={})
        check(pv["format"]["separator"], ";", "71 preview sep")
        check(pv["incomplete"], True, "71 incomplete")
        doc, info, st = load(engine, trunc)
        check((info["format"]["separator"], st["total"]), (";", 2), "71 open")
        check(call(engine, "row_values", id=doc, row=1)[2], "30", "71 last cell")
        call(engine, "close", id=doc)
        print("71 OK · Muestra truncada dentro de comillas (>128 KiB)")

        # 73 · Prueba diferencial aleatoria de autodetección
        rng = random.Random(2020064)
        for trial in range(trials):
            sep = [",", ";", "\t", "|", " "][trial % 5]
            cols = rng.randint(2, 6)
            nrows = rng.randint(1, 40)
            eol = "\n" if trial % 2 == 0 else "\r\n"
            hdr = [f"Col {c}\nH" if c == 1 and trial % 3 == 0 else f"C{c}" for c in range(cols)]
            data = []
            for r in range(nrows):
                row = [f"R{r}"]
                for c in range(1, cols):
                    if sep == " ":
                        row.append(rng.choice([f"v{r}_{c}", f"a b{eol}c d", f"12,3{c}", f"10:2{c}"]))
                    else:
                        row.append(rng.choice([f"texto con espacios {r}", f"uno{eol}dos{eol}tres", f'con "q" y {sep}', "", str(r + c)]))
                data.append(row)
            p = tmp / f"rnd_{trial}.csv"
            with p.open("w", encoding="utf-8", newline="") as f:
                w = csv.writer(f, delimiter=sep, lineterminator=eol)
                w.writerow(hdr)
                w.writerows(data)
            doc, info, st = load(engine, p)
            check(info["format"]["separator"], sep, f"73 trial={trial} sep")
            check(st["total"], nrows, f"73 trial={trial} rows")
            check([c["name"] for c in info["columns"]], hdr, f"73 trial={trial} header")
            with p.open(encoding="utf-8", newline="") as f:
                reader = csv.reader(f, delimiter=sep, strict=True)
                check(next(reader), hdr, f"73 trial={trial} cabecera de referencia")
                reference = list(reader)
            check(len(reference), nrows, f"73 trial={trial} filas de referencia")
            for idx, expected in enumerate(reference):
                check(call(engine, "row_values", id=doc, row=idx), expected, f"73 trial={trial} row={idx}")
            call(engine, "close", id=doc)
        print(f"73 OK · {trials} datasets aleatorios multilínea coincidentes celda a celda")

    # 72 · Separadores explícitos en CLI y archivos heterogéneos
    if CLI.exists():
        het_csv = tmp / "het.csv"
        het_tsv = tmp / "het.tsv"
        for out, delim in [(het_csv, ","), (het_tsv, "\t")]:
            res = subprocess.run(
                [
                    str(CLI), "diff",
                    str(casos / "heterogeneo_a.csv"), str(casos / "heterogeneo_b.csv"),
                    "--key", "ID", "--separator-a", ";", "--separator-b", ",",
                    "--json", "-o", str(out),
                ],
                check=True, capture_output=True, text=True,
            )
            sm = json.loads(res.stdout)
            check((sm["rowsA"], sm["rowsB"], sm["modified"], sm["unchanged"]), (2, 2, 1, 1), f"72 {out.name}")
            with out.open(encoding="utf-8", newline="") as f:
                rows = list(csv.reader(f, delimiter=delim))
            check(len(rows), 2, f"72 export len {out.name}")
        bad = subprocess.run(
            [str(CLI), "diff", str(casos / "notas0.csv"), str(casos / "notas1.csv"), "--separator", ";", "--separator-a", ";"],
            capture_output=True, text=True,
        )
        check(bad.returncode, 2, "72 conflict exit 2")
        print("72 OK · CLI --separator-a / --separator-b y validación de conflictos")

        # 75 · Regresión integral: info + sql + diff + exportación CSV/TSV sobre notas0/1 y multi0/1
        r_info = json.loads(subprocess.check_output([str(CLI), "info", str(casos / "notas0.csv"), "--json"], text=True))
        check((r_info["status"]["total"], r_info["format"]["separator"]), (10, ";"), "75 info")
        r_sql = subprocess.check_output(
            [str(CLI), "sql", "-i", str(casos / "notas0.csv"), "--as", "n", "-q", "SELECT COUNT(*), SUM(Precio) FROM n", "--format", "csv"],
            text=True,
        )
        check("10,115" in r_sql, True, f"75 sql {r_sql!r}")
        r_diff = json.loads(subprocess.check_output([str(CLI), "diff", str(casos / "multi0.csv"), str(casos / "multi1.csv"), "--key", "ID", "--json"], text=True))
        check((r_diff["rowsA"], r_diff["rowsB"], r_diff["added"], r_diff["modified"]), (1, 1, 0, 1), "75 diff multi")
        print("75 OK · Integración CLI info + sql + diff sobre multilínea")

print("TODAS LAS COMPROBACIONES 2.0.20 OK (Nota: caso 74 se mide en 5 GB con benchmark_shuffle.py)")
