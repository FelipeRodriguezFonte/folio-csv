#!/bin/bash
# Ejecutar desde la raíz de Visor-Csv en el Mac de pruebas.
set -euo pipefail
export LC_ALL=C
original=datos-prueba/Pedidos-5GB.csv
herramientas=$(cd "$(dirname "$0")" && pwd)
test -f "$original" && test "$(stat -f %z "$original")" = 4999999875 || { echo "Falta el CSV original de 4.999.999.875 bytes"; exit 1; }
for f in "$herramientas"/{shuffle.cpp,benchmark_shuffle.py} src-tauri/target/release/examples/bridge; do
  test -f "$f" || { echo "Falta $f"; exit 1; }
done
test -x src-tauri/target/release/examples/bridge
test "$(df -k . | awk 'END {print $4}')" -gt 12582912 || { echo "Deja 12 GiB libres para esta prueba"; exit 1; }
mkdir -p .build
dir=$(mktemp -d .build/qa-XXXXXXXX)
echo "Directorio nuevo de pruebas: $dir"
cp "$herramientas/shuffle.cpp" "$dir/"
sed "s|\\.build/keytest/|$dir/|g" "$herramientas/benchmark_shuffle.py" > "$dir/medir.py"
sed "s|\\.build/keytest/|$dir/|g" "$herramientas/ciclos.py" > "$dir/ciclos.py"
(cd "$dir" && clang++ -O3 -std=c++17 shuffle.cpp -o shuffle && ./shuffle)
test "$(shasum -a 256 "$dir/edits.txt" | cut -d' ' -f1)" = 00093954ff04a2f199c216953aa04a3143aec31bec6574e90cead6346a9a5359
test "$(stat -f %z "$dir/shuffle.csv")" = 5000035103
echo "Copia y posiciones verificadas. Desde la raíz del proyecto ejecuta"
echo "QA=$dir"
echo 'python3 -u "$QA/medir.py" full'
