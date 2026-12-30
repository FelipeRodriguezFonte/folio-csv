"""Contrasta el CSV o TSV de Estado y Ciudad (A original, B desordenado)."""
import csv
from pathlib import Path
import sys

def require(test, message):
    if not test:
        raise SystemExit(message)

if len(sys.argv) != 3:
    raise SystemExit("Uso: python3 validar_exportacion.py edits.txt informe.csv")
edits, report = map(Path, sys.argv[1:])
expected = {f"PED-{int(line.split()[0]):08d}" for line in edits.read_text().splitlines()}
require(len(expected) == 10000, "Referencia incorrecta")
with report.open(encoding="utf-8-sig", newline="") as src:
    rows = csv.DictReader(src, delimiter="\t" if report.suffix.lower() == ".tsv" else ",")
    require(rows.fieldnames == ["Tipo","Clave","Columna","Antes","Después"], "Cabecera incorrecta")
    for i, row in enumerate(rows, 1):
        key = row["Clave"]
        require(key in expected, f"Registro {i}: clave repetida o inesperada {key}")
        require(row["Tipo"]=="Modificada" and row["Columna"]=="Estado" and
                row["Después"]=="Revisado_TEST" and row["Antes"]!=row["Después"],
                f"Registro {i}: cambio incorrecto para {key}")
        expected.remove(key)
require(not expected, f"Faltan {len(expected)} pedidos")
print("OK: 10.000 pedidos distintos, todos los cambios esperados en Estado.")
