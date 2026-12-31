"""Casos 50 a 60 (Folio CSV 2.0.17). Verifica NEW-10, NEW-11, NEW-12 y NEW-13."""
import json
from pathlib import Path
import subprocess
import time

casos = Path(__file__).resolve().parent / "casos"


def call(engine, action, **args):
    print(json.dumps(dict(action=action, **args)), file=engine.stdin, flush=True)
    response = json.loads(engine.stdout.readline())
    if "error" in response:
        raise RuntimeError(response)
    return response["data"]


def load(engine, name):
    doc = call(engine, "open", path=str(casos / name), format={})["id"]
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


with subprocess.Popen(
    ["src-tauri/target/release/examples/bridge"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
) as engine:
    # 50 · NEW-10: columna duplicada excluida conserva posición
    a, b = load(engine, "adv_rep_a.csv"), load(engine, "adv_rep_b.csv")
    for disk in (False, True):
        r = call(
            engine,
            "compare",
            id=a,
            other=b,
            disk=disk,
            options={"caseSensitive": True, "keyColumn": "Pedido"},
            rules={"keys": [2], "pairs": [[1, 1], [2, 2]]},
        )
        sm = r["summary"] if disk else r
        check(sm["ignoredColumns"], ["Valor (columna 1)"], f"50 disk={disk}")
        rows = r["rows" if disk else "samples"]
        check([c["column"] for c in rows[0]["changes"]], ["Valor (columna 2)"], f"50 label disk={disk}")
        if disk:
            call(engine, "close_diff", report=r["report"])
    print("50 OK · NEW-10 Excluidas: Valor (columna 1)")

    # 51 · NEW-11: duplicado únicamente en B
    ba, bb = load(engine, "b_dup_a.csv"), load(engine, "b_dup_b.csv")
    for disk in (False, True):
        r = call(
            engine,
            "compare",
            id=ba,
            other=bb,
            disk=disk,
            options={"caseSensitive": True, "keyColumn": "Pedido"},
            rules={"keys": [0], "pairs": [[0, 0], [1, 2]]},
        )
        sm = r["summary"] if disk else r
        check(sm["onlyInB"], ["Valor (columna 2)"], f"51 onlyInB disk={disk}")
        rows = r["rows" if disk else "samples"]
        check([c["column"] for c in rows[0]["changes"]], ["Valor → Valor (columna 3)"], f"51 label disk={disk}")
        if disk:
            call(engine, "close_diff", report=r["report"])
    print("51 OK · NEW-11 Duplicado solo en B: Valor → Valor (columna 3)")

    # 52 · NEW-12: datos subyacentes sin pérdida
    pdoc = load(engine, "precision_2017.csv")
    g = call(engine, "group_by", id=pdoc, options=dict(column=0, valueColumn=1, filteredOnly=False))
    by_name = {row["value"]: row["sum"] for row in g["groups"]}
    for k, exp in [
        ("Cero", 0.0),
        ("CeroNeg", 0.0),
        ("Decima", 0.1),
        ("Micro", 1e-6),
        ("MedioMicro", 5e-7),
        ("NegMicro", -1e-6),
        ("Frontera", 0.00015),
        ("DiezMil", 0.100001),
        ("UnoFrac", 1.000001),
        ("Grande", 2892131764.17),
    ]:
        check(by_name[k], exp, f"52 {k}")
    print("52 OK · NEW-12 Valores subyacentes exactos (comprobar también pantalla en UI)")

    # 55 / 57 · Unicode case folding y colisiones
    ua, ub = load(engine, "ci_unicode_a.csv"), load(engine, "ci_unicode_b.csv")
    for disk in (False, True):
        r = call(engine, "compare", id=ua, other=ub, disk=disk, options={"caseSensitive": False, "keyColumn": "ID"})
        sm = r["summary"] if disk else r
        check((sm["added"], sm["removed"], sm["modified"], sm["unchanged"]), (0, 0, 1, 4), f"57 disk={disk}")
        check(sm["repeatedKey"], False, f"57 repeatedKey disk={disk}")
        if disk:
            call(engine, "close_diff", report=r["report"])
    print("57 OK · Unicode case-insensitive (ß/ẞ, İ/i̇, ñ/Ñ, Cádiz/CÁDIZ)")

    ca, cb = load(engine, "ci_colision_a.csv"), load(engine, "ci_colision_b.csv")
    for disk in (False, True):
        r = call(engine, "compare", id=ca, other=cb, disk=disk, options={"caseSensitive": False, "keyColumn": "ID"})
        sm = r["summary"] if disk else r
        check(sm["repeatedKey"], True, f"55 repeatedKey disk={disk}")
        if disk:
            call(engine, "close_diff", report=r["report"])
    print("55 OK · Colisiones al ignorar mayúsculas detectadas (ABC/abc, ßX/ẞX)")

print("TODAS LAS COMPROBACIONES SINTÉTICAS 2.0.17 OK")
