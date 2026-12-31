import csv
import sys
from itertools import islice
with open(sys.argv[1], encoding='utf-8-sig', newline='') as page, open(sys.argv[2], encoding='utf-8-sig', newline='') as report:
    rows = list(csv.reader(page, delimiter='\t'))
    expected = list(islice(csv.reader(report, delimiter='\t'), 101))
    if len(rows) != 101 or rows != expected or any(len(row) != 5 for row in rows):
        raise SystemExit('La página copiada no coincide con los primeros 100 cambios del informe.')
    print('OK · Cabecera y 100 cambios coincidentes en cinco columnas.')
