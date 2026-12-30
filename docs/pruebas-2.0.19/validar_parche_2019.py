"""Caso 64 (Folio CSV 2.0.19). Verifica unicidad de etiquetas finales con flecha '→' y salida CSV/TSV de folio-cli."""
import csv
import json
from pathlib import Path
import subprocess
import tempfile
import time

casos = Path(__file__).resolve().parent / "casos"


def call(engine, action, **args):
    print(json.dumps(dict(action=action, **args)), file=engine.stdin, flush=True)
    response = json.loads(engine.stdout.readline())
    if "error" in response:
        raise RuntimeError(response)
    return response["data"]


def load(engine, path, sep=";"):
    doc = call(engine, "open", path=str(path), format={"separator": sep})["id"]
    deadline = time.monotonic() + 15
    while True:
        status = call(engine, "status", id=doc)
        if status["error"] or time.monotonic() > deadline:
            raise RuntimeError(status)
        if status["ready"]:
            return doc
        time.sleep(0.01)


def check(actual, expected, label):
    if actual != expected:
        raise ValueError(f"[{label}] Se esperaba {expected!r}, obtenido {actual!r}")


def parse_report(path, delimiter):
    with open(path, encoding="utf-8", newline="") as f:
        rows = list(csv.reader(f, delimiter=delimiter))
    check(rows[0], ["Tipo", "Clave", "Columna", "Antes", "Después"], f"header {path.name}")
    return [(r[2], r[3], r[4]) for r in rows[1:]]


with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    with subprocess.Popen(
        ["src-tauri/target/release/examples/bridge"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as engine:
        # 64a · Emparejamiento automático (auto0.csv / auto1.csv)
        aa, ab = load(engine, casos / "auto0.csv"), load(engine, casos / "auto1.csv")
        exp_auto = [
            ("Valor (columna 2) → Valor (columna 2)", "10", "11"),
            ("Valor → Valor (columna 2)", "20", "21"),
        ]
        for disk in (False, True):
            r = call(engine, "compare", id=aa, other=ab, disk=disk, options={"keyColumn": "ID"})
            rows = r["rows" if disk else "samples"]
            got = [(c["column"], c["before"], c["after"]) for c in rows[0]["changes"]]
            check(got, exp_auto, f"64a disk={disk}")
            check(len({c[0] for c in got}), len(got), f"64a unique disk={disk}")
            if disk:
                call(engine, "close_diff", report=r["report"])
        print("64a OK · Automático sin colisión en modo rápido y disco")

        # 64b · Emparejamiento manual (flecha0.csv / flecha1.csv)
        ma, mb = load(engine, casos / "flecha0.csv"), load(engine, casos / "flecha1.csv")
        exp_man = [
            ("Valor (columna 2) → Valor (columna 3)", "10", "11"),
            ("Valor → Valor (columna 3)", "20", "21"),
        ]
        for disk in (False, True):
            r = call(
                engine,
                "compare",
                id=ma,
                other=mb,
                disk=disk,
                options={"keyColumn": "ID"},
                rules={"keys": [0], "pairs": [[0, 0], [1, 2], [2, 3]]},
            )
            rows = r["rows" if disk else "samples"]
            got = [(c["column"], c["before"], c["after"]) for c in rows[0]["changes"]]
            check(got, exp_man, f"64b disk={disk}")
            check(len({c[0] for c in got}), len(got), f"64b unique disk={disk}")
            if disk:
                call(engine, "close_diff", report=r["report"])
        print("64b OK · Manual sin colisión en modo rápido y disco")

        # 64c · Colisión doble y encadenada (flecha_doble_a.csv / flecha_doble_b.csv)
        ca, cb = load(engine, casos / "flecha_doble_a.csv"), load(engine, casos / "flecha_doble_b.csv")
        exp_chain = [
            "Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2) (columna 2 → columna 2)",
            "Valor → Valor (columna 2)",
            "Valor (columna 2) → Valor (columna 2)",
            "Valor (columna 2) → Valor (columna 2) (columna 2 → columna 2)",
        ]
        for disk in (False, True):
            r = call(engine, "compare", id=ca, other=cb, disk=disk, options={"keyColumn": "ID"})
            rows = r["rows" if disk else "samples"]
            cols = [c["column"] for c in rows[0]["changes"]]
            check(cols, exp_chain, f"64c disk={disk}")
            check(len(set(cols)), len(cols), f"64c unique disk={disk}")
            if disk:
                call(engine, "close_diff", report=r["report"])
        print("64c OK · Colisión doble y encadenada con preservación de literales")

    # 64d · folio-cli diff respetando extensión .csv (coma) y .tsv (tabulador)
    cli = Path("src-tauri/target/release/folio-cli")
    if cli.exists():
        for ext, delim in [("csv", ","), ("tsv", "\t")]:
            out = tmp / f"cli-auto.{ext}"
            subprocess.run(
                [str(cli), "diff", str(casos / "auto0.csv"), str(casos / "auto1.csv"), "--key", "ID", "-o", str(out)],
                check=True,
            )
            check(parse_report(out, delim), exp_auto, f"64d cli.{ext}")
        print("64d OK · folio-cli diff exporta CSV real (.csv) y TSV real (.tsv) sin colisiones")

print("TODAS LAS COMPROBACIONES 2.0.19 OK")
