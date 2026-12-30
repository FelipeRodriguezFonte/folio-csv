"""Contrasta el CSV de agrupaciones con una lectura independiente en céntimos."""
import csv
import sys
from collections import Counter
from decimal import Decimal


def referencia(origen):
    importes, filas = Counter(), Counter()
    with open(origen, encoding="utf-8-sig", newline="") as f:
        lector = csv.reader(f, delimiter=";")
        campos = next(lector)
        ciudad, importe = campos.index("Ciudad"), campos.index("Importe")
        for r in lector:
            nombre, valor = r[ciudad], r[importe]
            euros, centimos = valor.split(",")
            if not euros.isdigit() or len(centimos) != 2 or not centimos.isdigit():
                raise ValueError(f"Importe inesperado en línea {lector.line_num}: {valor}")
            importes[nombre] += int(euros) * 100 + int(centimos)
            filas[nombre] += 1
    return importes, filas


def validar(exportado, importes, filas):
    vistos = set()
    with open(exportado, encoding="utf-8-sig", newline="") as f:
        for r in csv.DictReader(f):
            nombre = r["Ciudad"]
            if nombre in vistos or nombre not in filas:
                raise ValueError(f"Grupo inesperado o repetido: {nombre}")
            vistos.add(nombre)
            total = Decimal(importes[nombre]) / 100
            n = filas[nombre]
            if (int(r["Filas"]) != n or int(r["Numéricos"]) != n
                    or Decimal(r["Suma"]) != total
                    or abs(Decimal(r["Promedio"]) - total / n) > Decimal("1e-10")):
                raise ValueError(f"{nombre}: se esperaban {n} filas y suma {total}, obtenido {r}")
    if vistos != set(filas) or len(vistos) != 36 or sum(filas.values()) != 34379765:
        raise ValueError(f"Cobertura incorrecta. Faltan {set(filas) - vistos}")
    print(f"OK: {len(vistos)} ciudades, {sum(filas.values())} filas. Sumas exactas en céntimos.")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Uso: python3 validar_sumas.py Pedidos-5GB.csv grupos-5GB.csv")
    validar(sys.argv[2], *referencia(sys.argv[1]))
