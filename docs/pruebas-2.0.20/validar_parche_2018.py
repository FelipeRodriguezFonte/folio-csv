"""Casos 61 y 62 (Folio CSV 2.0.18). Verifica separadores alfabéticos y colisión literal '(columna N)'."""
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


with subprocess.Popen(
    ["src-tauri/target/release/examples/bridge"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
) as engine:
    # 62 · Colisión de sufijo literal '(columna 2)'
    la, lb = load(engine, casos / "labels0.csv"), load(engine, casos / "labels1.csv")
    for disk in (False, True):
        r = call(engine, "compare", id=la, other=lb, disk=disk, options={"keyColumn": "ID"})
        rows = r["rows" if disk else "samples"]
        cols = [c["column"] for c in rows[0]["changes"]]
        check(cols, ["Valor (columna 2)", "Valor (columna 2) (columna 4)"], f"62 disk={disk}")
        if disk:
            call(engine, "close_diff", report=r["report"])
    print("62 OK · Etiquetas sin colisión: Valor (columna 2) / Valor (columna 2) (columna 4)")

    # 61 · Separador alfabético X / x en 8191, 8192 y 9000 filas (normal y B invertido)
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for n, sep, rev in [(8191, "X", False), (8192, "X", False), (8192, "x", False), (9000, "X", True)]:
            alt = sep.swapcase()
            pa, pb = tmp / f"a_{n}_{sep}.csv", tmp / f"b_{n}_{sep}.csv"
            pa.write_text(
                f"ID{sep}V{sep}W\n" + "".join(f"{i}{sep}ab{sep}cd{alt}ef\n" for i in range(n)),
                encoding="utf-8",
            )
            order = range(n - 1, -1, -1) if rev else range(n)
            pb.write_text(
                f"ID{sep}V{sep}W\n"
                + "".join(
                    f"{i}{sep}ab{alt}cd{sep}ef\n" if i == 5 else f"{i}{sep}ab{sep}cd{alt}ef\n"
                    for i in order
                ),
                encoding="utf-8",
            )
            a, b = load(engine, pa, sep), load(engine, pb, sep)
            for disk in (False, True):
                r = call(
                    engine,
                    "compare",
                    id=a,
                    other=b,
                    disk=disk,
                    options={"caseSensitive": False, "keyColumn": "ID"},
                    rules={"keys": [0], "pairs": [[0, 0], [1, 1], [2, 2]]},
                )
                sm = r["summary"] if disk else r
                check(sm["modified"], 1, f"61 n={n} sep={sep} rev={rev} disk={disk}")
                check(sm["unchanged"], n - 1, f"61 unchanged n={n} sep={sep} rev={rev} disk={disk}")
                if disk:
                    call(engine, "close_diff", report=r["report"])
            call(engine, "close", id=a)
            call(engine, "close", id=b)
    print("61 OK · Separadores alfabéticos X/x (8191, 8192 y 9000 invertido)")

print("TODAS LAS COMPROBACIONES 2.0.18 OK")
