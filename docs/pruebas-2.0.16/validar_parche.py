"""Casos 47 a 49. Comprueba el motor y los archivos exportados desde Folio."""
import csv
import json
from pathlib import Path
import subprocess
import sys
import time

casos = Path(__file__).resolve().parent / "casos"


def call(action, **args):
    print(json.dumps(dict(action=action, **args)), file=engine.stdin, flush=True)
    response = json.loads(engine.stdout.readline())
    if "error" in response:
        raise RuntimeError(response)
    return response["data"]


def load(name):
    doc = call("open", path=str(casos / name), format={})["id"]
    deadline = time.monotonic() + 15
    while True:
        status = call("status", id=doc)
        if status["error"] or time.monotonic() > deadline:
            raise RuntimeError(status)
        if status["ready"]:
            return doc
        time.sleep(0.01)


def check(actual, expected):
    if actual != expected:
        raise ValueError(f"Se esperaba {expected!r}, obtenido {actual!r}")


with subprocess.Popen(["src-tauri/target/release/examples/bridge"], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE, text=True) as engine:
    doc = load("decimales.csv")
    query = "SELECT Ciudad, SUM(Importe), AVG(Importe) FROM decimales GROUP BY Ciudad ORDER BY Ciudad"
    check(call("sql_query", id=doc, sql=query)["rows"],
          [["Madrid", "0.3", "0.15"], ["Vigo", "0.000001", "0.0000005"]])
    print("47 OK · SUM y AVG por ciudad")
    a, b = load("adv_rep_a.csv"), load("adv_rep_b.csv")
    for disk in (False, True):
        for pairs in ([[0, 0], [1, 1], [2, 2]], [[1, 1], [2, 2]]):
            result = call("compare", id=a, other=b, disk=disk, options={"keyColumn": "Pedido"},
                          rules={"pairs": pairs})
            rows = result["rows" if disk else "samples"]
            check(len(rows), 1)
            check([c["column"] for c in rows[0]["changes"]], ["Valor (columna 2)"])
            if disk:
                call("close_diff", report=result["report"])
    print("48 OK · Etiquetas en ambos modos con y sin la primera columna")
    groups = call("group_by", id=doc, options=dict(column=0, valueColumn=1, filteredOnly=False))
    vigo = next(row for row in groups["groups"] if row["value"] == "Vigo")
    check([vigo["sum"], vigo["avg"]], [0.000001, 0.0000005])
    print("49 OK · Datos del motor. Verificar también los valores visibles en pantalla.")

if len(sys.argv) != 4:
    sys.exit("Faltan archivos del caso 48. Uso: python3 validar_parche.py duplicadas.csv duplicadas.tsv copia.tsv")
for path, separator in zip(sys.argv[1:], [",", "\t", "\t"]):
    with open(path, newline="", encoding="utf-8-sig") as f:
        rows = list(csv.reader(f, delimiter=separator))
    check(rows, [["Tipo", "Clave", "Columna", "Antes", "Después"],
                 ["Modificada", "P2", "Valor (columna 2)", "40", "99"]])
    print("48 OK ·", path)
