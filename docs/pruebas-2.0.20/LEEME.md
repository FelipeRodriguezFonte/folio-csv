# Pruebas independientes de Folio CSV 2.0.20 en macOS

## Encargo para Codex

Actúa como responsable de pruebas. Ejecuta los 75 casos de este documento y entrega un informe con evidencias. Empieza por los casos 65 a 75 (hallazgo de prioridad ALTA de la auditoría 2.0.19 sobre autodetección de separadores multilínea y mejoras CLI). Después confirma la regresión de los casos 60 a 64, 50 a 59 y 01 a 49. Evalúa cada incidencia por separado y aporta evidencias del motor y de la interfaz. El objetivo principal es comprobar que Folio detecta correctamente el separador real en CSV con campos o cabeceras multilínea, identifica exactamente 10.000 pedidos modificados entre dos CSV de 5 GB con las filas desordenadas y mantiene la mediana total del motor por debajo de 10 segundos (tanto con `caseSensitive=true` como con `caseSensitive=false` y sin `rules` explícitos).

Trabaja en local, sin subir archivos a terceros. No modifiques el código del producto, los originales ni la instalación. Usa una carpeta nueva para salidas. No cierres documentos con trabajo del usuario. Si no tienes acceso al Mac, a un archivo, al motor o a la interfaz, marca los casos afectados como **Bloqueados** e indica el motivo. Distingue siempre entre una ejecución real, una revisión del código y los resultados de referencia. Los resultados históricos no cuentan como pruebas ejecutadas.

## Preparación

- Proyecto en este Mac, `/Users/feliperodriguezfonte/dev/Visor-Csv`. Aplicación, `~/Applications/Folio CSV.app`. Comprueba la versión y anota macOS, CPU, RAM, espacio libre y aplicaciones con mucha carga.
- La carpeta del plan incluye `casos/` con CSV sintéticos UTF-8 separados por punto y coma. Usa la primera fila como cabecera. Los ficheros grandes y los dos de la incidencia original están en el proyecto local, fuera del ZIP.
- Flujo habitual en Folio. Abre A, espera a que termine la lectura y elige **Analizar → Comparar con otro archivo…**. Selecciona B o pulsa **Abrir segundo archivo…**. Comprueba los nombres y el sentido A → B antes de comparar.
- Por defecto, usa **Pedido**, **Completo · en disco**, **Distinguir mayúsculas en los valores** activo y todas las columnas de datos. Desactiva normalizaciones y tolerancias. Si un caso pide columnas concretas, pulsa **Desmarcar comparaciones** y marca solo esas. No selecciones Pedido como valor adicional.
- Registra recuentos en orden **añadidas / eliminadas / modificadas / sin cambios**. Un registro con varias celdas cambiadas cuenta una sola vez. La exportación genera una línea lógica por celda distinta. Lee las exportaciones con un parser CSV o TSV para conservar campos multilínea.

## P0 · Corrección y rendimiento

| ID | Pasos | Criterio de aceptación |
|---|---|---|
| 01 | Abre la app instalada y carga `casos/A.csv`. | Versión 2.0.20. Cinco registros y cuatro columnas. Se leen los acentos y los importes. |
| 02 | Compara `datos-prueba/Pedidos-copia2.csv` con `datos-prueba/Pedidos-copia2-copia.csv`. Espera la detección automática. Selecciona Cliente y Ciudad como valores. | La clave detectada es Pedido. **0 / 0 / 2 / 24.848**. Solo cambia Ciudad en PED-34850 y Cliente en PED-34844. Ningún desplazamiento masivo. |
| 03 | En esos archivos pulsa **Cambiar configuración**. Repite con solo Ciudad, solo Cliente y después solo Estado. | Una modificación, otra y cero, respectivamente. Comprueba las claves del caso 02. La selección anterior no contamina el resultado. |
| 04 | Compara `A.csv` con `B-orden.csv`. Repite invirtiendo el sentido. | **0 / 0 / 0 / 5** en ambos sentidos. El orden no altera la identidad. |
| 05 | Compara `A.csv` con `B-mixto.csv` y selecciona Pedido manualmente si hace falta. | **1 / 1 / 1 / 3**. Se añade P06, se elimina P04 y P03 cambia de Cádiz a Vigo y de Devuelto a Entregado. |
| 06 | Prepara la copia grande según el apartado siguiente. Abre el original y la copia en Folio. | Cada archivo tiene 34.379.765 registros y 17 columnas. La app selecciona el informe completo y reconoce Pedido sin intervención. |
| 07 | En la interfaz, compara original → copia grande solo por Ciudad y Estado, emparejando por Pedido. | **0 / 0 / 10.000 / 34.369.765**. Todos los cambios corresponden a Estado. Guarda captura con archivos, clave y totales. |
| 08 | Ejecuta el protocolo de medición tres veces con procesos independientes. | Las tres ejecuciones terminan sin errores y verifican las 10.000 parejas de posiciones. La mediana de la suma por ejecución es **menor de 10 s**, incluyendo indexación. Informa también del peor tiempo y del pico de RAM. |
| 09 | Vuelve al resultado del caso 07. Recorrido de páginas 1 → 50 → 100 → 1. Revisa PED-00004192 y PED-00006841 en la primera página. | 100 páginas de 100 diferencias. La última muestra 9.901–10.000. Las posiciones A/B de esos pedidos son 4.192/5.772.403 y 6.841/19.091.215. El estado nuevo es Revisado_TEST. |
| 10 | En **Todas**, exporta el informe grande completo en CSV y en TSV. Ejecuta el validador para ambos. | Cabeceras correctas. Exactamente 10.000 claves distintas y esperadas, sin repeticiones ni omisiones. Cada una aporta un cambio en Estado a Revisado_TEST. |
| 11 | Sin reabrir los CSV grandes, cambia la selección a solo Ciudad, luego a solo Estado y después a ambas. Cronometra cada comparación. | Respectivamente 0, 10.000 y 10.000 modificaciones. Siempre cero altas y bajas. Tras volver a ambas, el resultado coincide con el del caso 07. |
| 12 | Invierte los dos archivos grandes y compara otra vez por Pedido, Ciudad y Estado. | Mismos totales. Las posiciones A/B y los valores anterior y posterior se invierten. No reutiliza una correspondencia en sentido erróneo. |

### Cómo reproducir la medición de 5 GB

La prueba original mantiene A en su orden inicial y baraja B de forma global. La semilla es 20261229. De los 34.379.765 registros, uno conserva por azar su posición. Se cambia Estado en 10.000 pedidos distintos. El original ocupa 4.999.999.875 bytes y la copia 5.000.035.103. Emplea el mismo Mac y la misma versión para comparar tiempos.

En Terminal, desde el proyecto local, usa estos comandos. Si has descomprimido el plan en otro sitio, ajusta PLAN a su ruta absoluta. Revisa el script antes de ejecutarlo. Requiere Python 3, clang++, los auxiliares incluidos en este paquete y el motor compilado en `src-tauri/target/release/examples/bridge`. Comprueba que corresponde a 2.0.20 antes de atribuirle los tiempos. Si necesitas compilarlo desde el proyecto de esa versión, usa `cargo build --release --locked --manifest-path src-tauri/Cargo.toml --example bridge` antes de medir. El script pide 12 GiB libres como margen para crear los archivos de prueba.

```bash
cd /Users/feliperodriguezfonte/dev/Visor-Csv
PLAN="$PWD/docs/pruebas-2.0.20"
plutil -extract CFBundleShortVersionString raw "$HOME/Applications/Folio CSV.app/Contents/Info.plist"
grep '^version =' src-tauri/Cargo.toml | head -1
bash "$PLAN/preparar.sh"
```

El preparador crea una carpeta nueva, compila el generador incluido, comprueba los tamaños y contrasta las posiciones con la referencia anterior. Copia en la misma terminal la línea **QA=…** que imprime al final. Para la interfaz, B es el archivo `shuffle.csv` de esa carpeta. En el selector de macOS puedes usar ⌘⇧G para acceder a la ruta oculta. Ejecuta las tres mediciones desde la raíz, sin otras comparaciones, generadores o compilaciones en paralelo.

```bash
set -o pipefail
for n in 1 2 3; do
  python3 -u "$QA/medir.py" full | tee "$QA/medicion-$n.log" || break
done
```

Cada proceso abre ambos archivos, detecta la clave y compara Ciudad y Estado. Debe aparecer `detected 0` (Pedido es la primera columna) y terminar con `verified 10000`. El comprobador recorre todas las páginas y coteja las posiciones A/B y la columna cambiada con `edits.txt`. Un fallo de validación invalida el resultado aunque el tiempo sea excelente. Conserva el registro del fallo. No sustituyas una ejecución lenta por otra más rápida.

Suma **indexed + detected seconds + compared** para cada ejecución y calcula la mediana de los tres totales. Excluye la generación de la copia, los clics, la exportación y la comprobación de páginas. No vacíes la caché del sistema. Anota por separado la experiencia de la app desde que eliges B hasta que aparecen los resultados, descontando el tiempo de selección manual. El motor y la interfaz tienen recorridos diferentes.

Guarda las dos exportaciones del caso 10 como `informe.csv` e `informe.tsv` en la carpeta QA. Desde la raíz del proyecto ejecuta lo siguiente.

```bash
python3 "$PLAN/validar_exportacion.py" "$QA/edits.txt" "$QA/informe.csv"
python3 "$PLAN/validar_exportacion.py" "$QA/edits.txt" "$QA/informe.tsv"
```

Si solo tienes la aplicación, registra los tiempos de interfaz y marca la medición del motor como bloqueada. Si solo tienes el ZIP, puedes ejecutar los casos con los CSV sintéticos cuando dispongas de Folio. No se incluyen datos del usuario ni instaladores en el ZIP.

## P1 · Situaciones que pueden producir resultados erróneos

| ID | Pasos | Criterio de aceptación |
|---|---|---|
| 13 | Tras el caso 11, cambia B por una segunda copia intacta de A con nombre diferente. Después vuelve al archivo barajado. | Cero cambios con la copia intacta y 10.000 con la barajada. No presenta el informe del archivo anterior. |
| 14 | Usa copias de trabajo de A y B-orden. En B cambia el Estado de P02 a Prueba sin guardar. Compara y luego deshaz la edición y repite. | Detecta únicamente P02 y después cero cambios. Los originales permanecen intactos. |
| 15 | En una copia de B-orden cambia el Pedido P02 a P99. Compara con A por Pedido. | **1 / 1 / 0 / 4**. P02 desaparece y P99 se añade. No asocia ambos por posición. |
| 16 | Compara A con B-columnas, que tiene distinto orden de filas y cabeceras. | Empareja por nombre. **0 / 0 / 0 / 5**. Comprueba antes de aceptar el resultado que las tres columnas de datos estén incluidas. |
| 17 | Compara sin-clave y sin-clave-2. Luego fuerza Grupo como clave. | No propone una columna repetida como identificador único. Al forzar Grupo avisa de las repeticiones y no inventa cambios. |
| 18 | En copias de A y B-orden vacía el Pedido de P05 en ambas. Abre de nuevo el diálogo. | No sugiere Pedido como clave válida. Puede proponer Importe si verifica que es único. |
| 19 | Compara A y B-mayusculas solo por Ciudad. Activa y desactiva **Distinguir mayúsculas en los valores**. | Cinco modificaciones con distinción y cero al ignorar mayúsculas. Mantiene la tilde de Cádiz. |
| 20 | Compara texto-A y texto-B por Pedido. Exporta el resultado y léelo con un parser. | Tres registros por archivo. Solo cambia Estado en P02, de «primera» y «segunda» en dos líneas a «primera» y «tercera». Respeta comillas, acentos y separadores internos. |
| 21 | Durante una detección grande usa **Elegir manualmente** y establece una opción distinta. Espera al menos cinco segundos. | La sugerencia tardía no sobrescribe la elección. Si terminó antes del clic, repite y marca bloqueado si no logras interceptarla. |
| 22 | Cancela una comparación grande mientras progresa. Repite la comparación del caso 07. | Vuelve a un estado utilizable. No queda un informe parcial como definitivo. La repetición da los recuentos correctos. |
| 23 | En el caso 05 filtra Modificadas, Añadidas y Eliminadas. Exporta cada filtro. | Cada filtro contiene solo la clave y el tipo correspondientes. Modificadas contiene dos registros de datos, ambos de P03. |
| 24 | En el caso 07 copia la primera página como TSV y compárala con el archivo TSV completo. | El portapapeles contiene las 100 diferencias de esa página y el archivo contiene las 10.000. No confundir cabecera con registro. |

## P2 · Análisis, exportaciones y foco

| ID | Pasos | Criterio de aceptación |
|---|---|---|
| 25 | En A elige **Analizar → Agrupar por…**. Agrupa por Ciudad, selecciona Importe, pulsa **Calcular**, exporta a CSV y vuelve a abrirlo. | Tres grupos. Madrid tiene 2 filas, suma 30 y media 15. Cádiz tiene 2, suma 70 y media 35. Oviedo tiene 1, suma y media 50. Total 150. Verifica también mínimos y máximos. |
| 26 | Repite con grupos-601 por Ciudad sobre Importe. Exporta CSV y copia TSV. | Ambos incluyen los 601 grupos, aunque solo se previsualicen 500. Cada grupo tiene una fila de importe 1. |
| 27 | Abre el original de 5 GB sin filtros. Agrupa por Ciudad y calcula sobre Importe. Exporta y reabre. | 36 grupos. La suma de la columna Filas es 34.379.765. Contrasta al menos tres grupos con la pantalla, permitiendo su redondeo visual. |
| 28 | En el buscador principal escribe carácter a carácter «Madrid», borra, escribe «14» y mueve el cursor al centro para insertar un dígito. Espera entre pulsaciones a que se actualice la tabla. | No hace falta volver a pulsar en el campo. Se mantienen el foco, el texto y la posición del cursor. |
| 29 | Repite la comprobación en la búsqueda de columnas, filtros, reemplazo, campos de comparación y editor SQL. En la página de diferencias escribe 100 de una vez y luego pulsa Ir. | Los campos editables retienen el foco y no se pierden letras ni números. Registra cada control por separado. |
| 30 | Ejecuta diez ciclos de abrir, comparar, cambiar columnas y cerrar el informe y los archivos. Observa memoria y temporales antes y después. | Sin bloqueos ni informes cruzados. Registra la evolución de memoria y cualquier temporal persistente. Una cifra alta aislada no demuestra una fuga. |

## P0 · Verificación específica de las seis incidencias

Ejecuta también estas pruebas aunque los 30 casos anteriores hayan pasado. Para cada una adjunta datos de antes y después y declara resuelta, parcial, reproducida o bloqueada. Usa el motor de la 2.0.20 y verifica la aplicación instalada por separado.

| ID | Incidencia y procedimiento | Condición de aceptación |
|---|---|---|
| 31 | **INC-01 · Memoria.** Tras detectar y comparar los CSV grandes, cierra solo B. Mantén A abierta y detecta contra A.csv pequeño. Repite cambiando a otro archivo sin cerrar B. Ejecuta los diez ciclos de abajo. | Debe soltarse la referencia al índice al cerrar cualquiera de sus extremos o detectar contra una pareja no elegible. No se debe reutilizar un índice obsoleto. Registra el RSS por ciclo y los temporales. Distingue una referencia viva de memoria ya liberada que el asignador mantiene residente. Comprueba también la prueba de Rust indicada abajo. |
| 32 | **INC-02 · Agrupación.** En el CSV de 5 GB abre Agrupar por y espera diez segundos sin tocar nada. Registra las solicitudes group_by. Elige Ciudad e Importe, espera y pulsa Calcular una vez. | Cero solicitudes antes del clic, una después. Sin aviso inicial de 50.000 grupos. Selectores disponibles desde el principio. Después aparecen 36 ciudades. |
| 33 | **INC-03 · Cabeceras.** Compara adv_d_a.csv y adv_d_b.csv con la distinción de mayúsculas activada. Invierte los documentos y repite. Comprueba además el caso 19. | La clave sugerida es pedido o PEDIDO, columna 0. Tres filas sin cambios en ambos sentidos. La distinción de mayúsculas sigue funcionando en los valores. |
| 34 | **INC-04 · Clave alternativa.** Compara adv_b_a.csv y adv_b_b.csv forzando Ciudad como clave. Incluye Estado y Pedido en ese orden. Repite en modo rápido y completo. | Advierte que Ciudad se repite y ofrece Pedido aunque Estado esté antes. Al aceptar, quedan dos modificadas, dos sin cambios y cero altas y bajas. |
| 35 | **INC-05 · TSV.** Copia la primera página del caso 07. Guárdala como pagina.tsv en QA y coteja con el informe completo. Repite con las modificadas del caso 05 y el texto multilínea del 20. | Mismas cinco cabeceras, orden y contenido que en la exportación del mismo ámbito. P03 aporta dos registros de datos, uno por celda. La página grande contiene 100 cambios. Los saltos dentro de celdas no crean registros adicionales. |
| 36 | **INC-06 · Versionado.** Revisa el historial y los cambios con los comandos siguientes. Verifica versión de paquete, Cargo, Tauri e instalación. | Los cambios del producto aparecen en commits locales identificables. No debe haber código de la entrega pendiente ni datos privados, informes de usuario o binarios incluidos en los commits. Distingue los archivos de datos locales sin seguimiento. |

Desde la raíz, tras preparar la variable QA y completar las mediciones de velocidad, ejecuta por separado estos controles. No lances compilaciones a la vez que las mediciones.

```bash
mkdir -p "$QA/temporales"
TMPDIR="$PWD/$QA/temporales" python3 -u "$QA/ciclos.py" | tee "$QA/memoria.log"
python3 "$PLAN/cotejar_pagina.py" "$QA/pagina.tsv" "$QA/informe.tsv"
cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --test diff_offline
npx tsc --noEmit
git status --short --branch
git log -3 --oneline
git diff --check
git diff --stat 8ae1f93..HEAD
```

Comprueba que se ejecuta la prueba de liberación de referencias llamada **closing_either_side_or_switching_to_an_ineligible_file_releases_mapping**. Amplía la auditoría con cancelación y reintento durante la comparación, identificadores UUID de 36 bytes, más de 100.000 cambios en una columna excluida y cabeceras repetidas. Reporta cualquier ambigüedad con un ejemplo mínimo.

## P0 · Regresión de NEW-01 y NEW-02

La coincidencia exacta debe tener prioridad en todo el conjunto de cabeceras. Solo después se emparejan las sobrantes ignorando mayúsculas. Cada columna de destino puede usarse una vez. Una correspondencia manual explícita prevalece. La casilla de mayúsculas sigue afectando a los valores.

En la raíz del proyecto, con PLAN definido como en el caso 08, compila el motor de esta versión. Ejecuta el verificador y conserva su salida. No reutilices el ejecutable de una auditoría anterior.

```bash
cargo build --release --locked --manifest-path src-tauri/Cargo.toml --example bridge
python3 "$PLAN/cabeceras.py"
```

El verificador opera sobre archivos sintéticos. Contrasta también los casos en la aplicación instalada. Para cada resultado registra la clave, las parejas por índice (base cero), los recuentos y la diferencia entre modo rápido y completo. Repite con distinción de mayúsculas activada y desactivada.

| ID | Procedimiento | Criterio de aceptación |
|---|---|---|
| 37 | **NEW-01**. Compara adv_col_a.csv y adv_col_b.csv. Invierte los documentos. Prueba tanto id como ID. | La detección selecciona la primera columna, nunca Ciudad. Parejas [[0,1],[1,0],[2,2]]. Dos filas intactas y ningún cambio, alta o baja. |
| 38 | **NEW-02**. Compara adv_d_a.csv y adv_d_b.csv en ambos sentidos por Pedido. Contrasta la petición sin rules, con rules vacío y con pairs explícitos. | La detección devuelve 0 y no aparece ningún error de clave. Las tres rutas producen [[0,0],[1,1]], tres filas intactas y cero diferencias. |
| 39 | Compara prioridad-A.csv y prioridad-B.csv. La primera columna Id no tiene pareja exacta, pero las dos siguientes sí. | Parejas [[0,2],[1,0],[2,1],[3,3]]. Dos filas intactas. La primera no consume el destino de las columnas posteriores. |
| 40 | Compara adv_rep_a.csv y adv_rep_b.csv por Pedido. Inspecciona ambas columnas Valor. | Se conserva el orden de aparición. Solo cambia el segundo Valor de P2 de 40 a 99. Una fila intacta y una modificada. |
| 41 | Compara unicode-A.csv y unicode-B.csv por Código. Comprueba los acentos de las ciudades. | Código se empareja con CÓDIGO. Parejas [[0,1],[1,0]]. Dos filas intactas. No se eliminan tildes al comparar cabeceras. |
| 42 | Compara manual-A.csv y manual-B.csv. Después cruza Salida con Llegada y Llegada con Salida en Opciones avanzadas. Mantén Pedido como clave. | La configuración automática da dos modificadas. Con las parejas manuales [[0,0],[1,2],[2,1]] quedan dos intactas. Cambiar la sensibilidad de los valores no debe borrar el ajuste. |

Anota cualquier discrepancia entre la clave sugerida, la configuración que muestra la interfaz y el informe generado. No declares corregida NEW-02 basándote únicamente en la interfaz, ya que esta envía pares explícitos. Registra la carga de CPU externa y mide sin compilar ni ejecutar otras pruebas en paralelo. Separa cualquier medición con carga de la tanda en reposo.

## P0 · Verificación de NEW-03 a NEW-06

Usa la app instalada para las pruebas manuales y el código de la misma versión para las automatizadas. Adjunta una captura o registro por incidencia. Si usas un error simulado, identifícalo expresamente.

| ID | Prueba | Resultado esperado |
|---|---|---|
| 43 | **NEW-03**. Abre adv_rep_a.csv y adv_rep_b.csv por Pedido. Comprueba los controles de clave, las casillas, el emparejamiento avanzado y el detalle. Prueba cada Valor por separado. | Se ven «Valor (columna 1)» y «Valor (columna 2)». Solo la primera da 2 intactas. Solo la segunda da 1 intacta y 1 modificada, P2 de 40 a 99. Pedido conserva su nombre. |
| 44 | **NEW-04**. Ejecuta la prueba de liberación del caso 31. Comprueba que se crea de nuevo la pareja A/B antes de probar A/C y C/B con C no elegible, y antes de cerrar A o B. Repite los diez ciclos grandes. | En los cuatro caminos se libera la referencia anterior. Verifica el resultado de la referencia débil y los temporales. No deduzcas la retención solo del RSS del proceso. |
| 45 | **NEW-05**. Ejecuta el test de lectura fallida de B. Inspecciona la respuesta simulada de apertura con ready falso y error. Prueba también un error tras iniciar la lectura, si puedes reproducirlo. Elige otro B válido. | Mensaje de error legible, sin espera ni búsqueda indefinidas. Comparar queda desactivado. No se lanza detección con B ya fallido. El archivo válido limpia el error, hace una detección y permite comparar. |
| 46 | **NEW-06**. Exporta el caso 27 sin filtros como grupos-5GB.csv y ejecuta el validador inferior. Abre decimales.csv y contrasta suma y promedio en agrupaciones, estadísticas y tabla dinámica. | Las 36 sumas cuadran en céntimos para 34.379.765 registros. En Madrid del fichero pequeño se obtienen 0,30 y 0,15. En Vigo se conserva la suma 0,000001. Comprueba los valores sin redondeo visual. |

Desde la raíz, con PLAN y QA definidos como en el caso 08, ejecuta las pruebas por separado de las mediciones de velocidad. El validador de importes recorre todo el original en Python y compara los decimales exportados con céntimos enteros. Exige igualdad en las sumas y tolera una diferencia absoluta de hasta 1e-10 en los promedios.

```bash
cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --test diff_offline --test document --test pivot
npx playwright test tests/app.spec.ts -g 'comparar identifica las columnas repetidas|comparar sale de la espera'
python3 "$PLAN/validar_sumas.py" datos-prueba/Pedidos-5GB.csv "$QA/grupos-5GB.csv"
```

## P0 · Verificación de la 2.0.20

Prepara PLAN y QA con el apartado del caso 08. Usa el motor recién compilado de 2.0.20 y abre los CSV pequeños en la aplicación instalada. Para el caso 47, evita tener dos archivos abiertos con el mismo alias.

| ID | Prueba | Resultado esperado |
|---|---|---|
| 47 | **NEW-07**. Abre decimales.csv, ejecuta la consulta inferior y exporta el resultado. Contrasta los valores con Agrupar por. Repite con DISTINCT, valores vacíos y negativos en un CSV temporal. | Madrid suma 0,3 y promedia 0,15. Vigo suma 0,000001 y promedia 0,0000005. Sin residuos decimales en estas cantidades. Los grupos sin números devuelven NULL. |
| 48 | **NEW-08**. Compara adv_rep_a.csv con adv_rep_b.csv por Pedido. Deja marcado solo el segundo Valor. En modo disco guarda duplicadas.csv y duplicadas.tsv en QA y pega la copia de página en copia.tsv sin editarla. Repite en modo rápido y con ambas casillas. | En las tres salidas aparece una modificación de P2, de 40 a 99, con «Valor (columna 2)». Comprueba las cinco columnas y que las cabeceras únicas conserven su nombre. |
| 49 | **NEW-09**. En decimales.csv agrupa por Ciudad sobre Importe. Captura la fila de Vigo y revisa suma y promedio. Prueba también importes individuales de -0,000001 y 0. Exporta y coteja los valores subyacentes. | La pantalla muestra 0,000001 y 0,0000005 para Vigo. La cantidad negativa conserva su signo y el cero se ve como 0. No basta con comprobar el archivo exportado. |

```sql
SELECT Ciudad, SUM(Importe), AVG(Importe)
FROM decimales GROUP BY Ciudad ORDER BY Ciudad
```

Guarda la copia de página en UTF-8. En macOS puedes ejecutar el primer comando inmediatamente después de copiar la página. Evita copiar el comando al portapapeles en ese momento.

```bash
pbpaste > "$QA/copia.tsv"
python3 "$PLAN/validar_parche.py" "$QA/duplicadas.csv" "$QA/duplicadas.tsv" "$QA/copia.tsv"
cargo test --release --locked --manifest-path src-tauri/Cargo.toml --test sql_cli --test diff_offline
npx playwright test tests/app.spec.ts -g 'comparar identifica las columnas repetidas|agrupar muestra importes'
```

Registra por separado los resultados del motor y los de la interfaz. Comprueba también un identificador repetido en posiciones no contiguas y cifras pequeñas de ambos signos. Los resultados finales se representan en coma flotante. Distingue la precisión de cálculo del formato visual.

## P0 · Verificación de la 2.0.20 (NEW-10 a NEW-13 y auditorías 2.0.18–2.0.19)

| ID | Prueba | Resultado esperado |
|---|---|---|
| 50 | **NEW-10**. Compara `adv_rep_a.csv` con `adv_rep_b.csv` por `Pedido`, dejando marcado solo `Valor (columna 2)`. | `Excluidas: Valor (columna 1).` en UI y en `ignoredColumns` (rápido y disco). |
| 51 | **NEW-11**. Compara `b_dup_a.csv` (`Pedido;Valor`) con `b_dup_b.csv` (`Pedido;Valor;Valor`) con parejas manuales `[[0,0],[1,2]]`. | En pantalla muestra dos rótulos separados (`Valor` bajo A y `Valor (columna 3)` bajo B). En motor, CSV, TSV y portapapeles emite `Valor → Valor (columna 3)`. `onlyInB` incluye `Valor (columna 2)`. |
| 52 | **NEW-12**. Abre `precision_2017.csv` y verifica Agrupar por, Estadísticas, Tabla dinámica y barra de selección. | `0`, `0` (`-0,0`), `0,1`, `0,000001`, `0,0000005`, `-0,000001`, `0,00015`, `0,100001`, `1,000001`, `2.892.131.764,17`, con `title` exacto y CSV intacto. |
| 53 | **NEW-13**. En 5 GB con filas desordenadas, compara con `caseSensitive=false` (`Ciudad+Estado` y `todas las columnas`) y sin `rules` explícitos (`options: {"keyColumn":"Pedido"}`). | `0/0/10.000/34.369.765` verificados contra `edits.txt`. Mediana `< 10 s` en reposo y `< 5 GiB` RSS usando `aligned/permutation`. |
| 54 | **Equivalencia diferencial**. Compara el motor optimizado (`diff_offline`) frente al motor de referencia (`diff`) con datos aleatorios mixtos y Unicode. | Recuentos y `repeatedKey` idénticos al 100 %. |
| 55 | **Colisiones al plegar mayúsculas**. Compara `ci_colision_a.csv` con `ci_colision_b.csv` con `caseSensitive=false` (y un dataset `>= 9.000` filas). | Detecta la colisión (`ABC`/`abc`, `ßX`/`ẞX`), cae con seguridad a `runs.rs` y marca `repeatedKey=true`. |
| 56 | **Rendimiento 17 columnas**. Mide `caseSensitive=true` y `false` comparando las 17 columnas en 5 GB (3 ejecuciones). | Mediana `< 10 s` en reposo, `10.000/10.000` exactas, `0` temporales persistentes. |
| 57 | **Unicode y normalización de claves**. Compara `ci_unicode_a.csv` con `ci_unicode_b.csv` con `caseSensitive=false`. | `0/0/1/4` (`ABC` cambia `Estado` a `MOD`; `ß/ẞ`, `İ/i̇`, `ñ/Ñ`, `Cádiz/CÁDIZ` y `Ped_1` coinciden sin cambios). |
| 58 | **Memoria y reutilización del índice**. Reutiliza el índice cambiando columnas y sensibilidad; ejecuta 10 ciclos `ciclos.py`. | `< 5 GiB` RSS, `0` temporales persistentes y liberación de referencias verificada. |
| 59 | **Cancelación y recuperación en ruta rápida CI**. Cancela y reintenta una comparación `caseSensitive=false` en 5 GB. | Cancelación limpia y reintento exacto sin resultados parciales. |
| 60 | **Regresión de rendimiento de rutas previas**. Repite `caseSensitive=true` (`S1_cs_ce`), `B → A` (`S6_inv_cs`) e idénticos desordenados (`S7_intact_cs`) en 5 GB con **mediciones alternadas en reposo** (orden rotado entre `2.0.16`, `2.0.18` y `2.0.19`). | Sin degradación consistente respecto a 2.0.16 (`~5,4–5,7 s` en reposo) y `< 10 s` en todas las ejecuciones. |
| 61 | **Separador alfabético en `NEW-13`**. Compara archivos con separador `X` y `x` (`8191`, `8192` y `9000` filas, `5XabXcdxef` → `5XabxcdXef`) sin distinguir mayúsculas. | `modified=1` en modo rápido y en modo disco en todos los tamaños y órdenes. |
| 62 | **Colisión de sufijo literal `(columna N)`**. Compara `labels0.csv` y `labels1.csv` (`ID;Valor;Valor;Valor (columna 2)`). | Dos etiquetas distintas: `Valor (columna 2)` y `Valor (columna 2) (columna 4)` en modo rápido, disco y UI. |
| 63 | **Dígitos representables y límites en `NEW-12`**. Valida `src/numberFormat.ts` con `1234567890.123456`, `123456789012345.5`, `Number.MAX_VALUE` y `Number.MIN_VALUE`. | `1.234.567.890,123456`, `123.456.789.012.345,5`, `1,79769E308` (no `∞`) y `5E-324` (no `0`). |
| 64 | **Colisiones de etiquetas finales con flecha `→` y salida CLI `.csv`/`.tsv`**. Compara `auto0.csv`/`auto1.csv` (automático), `flecha0.csv`/`flecha1.csv` (manual `[[0,0],[1,2],[2,3]]`) y `flecha_doble_a.csv`/`flecha_doble_b.csv` (encadenado). | Unicidad estricta de todas las etiquetas finales en modo rápido, disco, portapapeles, CSV y TSV, preservando cabeceras literales. `folio-cli diff -o *.csv` escribe coma y `-o *.tsv` escribe tabulador. |
| 65 | **Autodetección con notas multilínea (`notas0/1.csv`)**. Abre y compara en motor, interfaz y CLI (con y sin `--key ID`). | Separador `;` (nunca espacio), cabecera `["ID", "Notas", "Precio"]`, `10` registros por archivo, clave `ID` (índice `0`), recuentos **`0 / 0 / 1 / 9`**. |
| 66 | **Autodetección con cabeceras multilínea (`precio0/1.csv`)**. Abre y compara en motor, interfaz y CLI (con y sin `--key ID`). | Separador `;`, `1` registro por archivo, clave `ID`, recuentos **`0 / 0 / 1 / 0`** (`24 → 25`). |
| 67 | **Colisiones de flecha combinadas con cabeceras multilínea (`multi0/1.csv`)**. Abre y compara en modo rápido, disco, interfaz y CLI. | Separador `;`, `1` registro por archivo (no `6`/`7`), recuentos **`0 / 0 / 1 / 0`**, `3` celdas modificadas con `3` etiquetas finales distintas y saltos de línea preservados. |
| 68 | **Archivos pequeños y fronteras de 32 registros**. Genera CSV multilínea con `;` y espacios internos para `1, 2, 10, 31, 32, 33, 100, 1.000` y `10.000` registros. | Separador `;`, anchura `3` y recuento lógico exacto `N` en todos los tamaños. |
| 69 | **Separadores de espacio legítimos y una sola columna**. Abre `espacios_legitimos.csv` y `una_columna.csv`. | `espacios_legitimos.csv` detecta `' '` con `3` filas × `4` columnas (conservando `12:30` y `10,50`). `una_columna.csv` conserva `1` columna y `2` filas (`San Sebastián`, `A Coruña`). |
| 70 | **Comillas escapadas, CRLF, separadores internos y archivo sin cabecera**. Abre `comillas_escapadas.csv` y `sin_cabecera_multi.csv` (`noHeader: true`). | Separador `;` en ambos; `comillas_escapadas.csv` conserva `dice "hola;mundo"` en `2` filas × `3` columnas; `sin_cabecera_multi.csv` lee `2` filas × `3` columnas. |
| 71 | **Muestras truncadas dentro de campos entrecomillados**. Genera CSV `;` con un segundo registro `> 128 KiB` que contiene saltos y espacios y corta el búfer dentro de comillas. | Vista previa devuelve `separator=";"` e `incomplete=true`; apertura devuelve `separator=";"`, `2` filas completas y celda final `"30"`. |
| 72 | **Separadores explícitos de CLI y archivos heterogéneos**. Ejecuta `folio-cli diff` sobre `heterogeneo_a.csv` (`;`) y `heterogeneo_b.csv` (`,`) con `--separator-a ";" --separator-b ","`, `--separator` y casos de error. | `2/2` filas, `0/0/1/1`, `-o *.csv` usa `,` y `-o *.tsv` usa `\t`. Conflictos (`--separator` + `--separator-a`), duplicados e inválidos (`""`, `"\""`, salto de línea) salen con código `2`. Rechaza sobrescribir orígenes y enlaces simbólicos. |
| 73 | **Prueba diferencial aleatoria de autodetección**. Ejecuta `50`–`100` datasets aleatorios multilínea con `,`, `;`, `\t`, `|` y `' '` y coteja celda a celda contra `csv.reader` / `csv::ReaderBuilder` independiente con el separador real conocido. | `100 %` coincidencia en separador detectado, cabecera, número de filas y contenido exacto de las celdas. |
| 74 | **Rendimiento de detección e indexación en 5 GB**. Mide apertura/autodetección/indexación + `S1`–`S8` y contraste rotado frente a `2.0.19` en 5 GB. | `10.000/10.000` parejas exactas, `0` FP/FN, mediana total `< 10 s`, RSS `< 5 GiB`, `0` temporales persistentes y sin degradación consistente frente a `2.0.19`. |
| 75 | **Regresión integral de apertura, SQL, comparación y exportación**. Ejecuta `folio-cli info`, `sql` (`SELECT COUNT(*), SUM(Precio)` -> `10,115`) y `diff` con exportación CSV/TSV sobre `notas0/1.csv` y `multi0/1.csv`. | Todas las operaciones devuelven los recuentos y sumas exactos de los registros lógicos reales (`10` filas, suma `115` en `notas0.csv`; `1/1`, `0/0/1/0` en `multi0/1.csv`). |

```bash
python3 "$PLAN/validar_parche_2020.py"
python3 "$PLAN/validar_parche_2019.py"
python3 "$PLAN/validar_parche_2018.py"
python3 "$PLAN/validar_parche_2017.py"
cargo test --release --locked --manifest-path src-tauri/Cargo.toml
npx playwright test
```

## Informe que debes devolver

1. **Veredicto**. Indica si se verificaron los 10.000 cambios y si se logró una mediana inferior a 10 s. Si falta evidencia, marca el objetivo como no comprobado.
2. **Entorno y método**. Versión, CPU, RAM, macOS, archivos, orden A/B, columnas, modo, fecha y distinción entre mediciones de motor e interfaz.
3. **Mediciones**. Completa la tabla sin descartar resultados lentos. El RSS del comprobador es una estimación muestreada cada 200 ms durante detección y comparación.
4. **Cobertura**. Entrega una fila por ID con estado Aprobado, Fallido, Bloqueado o No ejecutado, resultado observado y evidencia. Separa los casos ejecutados en pantalla de los automatizados.
5. **Incidencias**. Incluye prioridad, pasos mínimos, resultado esperado y real, frecuencia, capturas y registros. Señala primero pérdidas de datos, falsos positivos o negativos, cierres y bloqueos. No apliques correcciones durante esta revisión.
6. **Limpieza**. Conserva el informe y las evidencias. Cierra solo documentos de prueba. Retira únicamente las copias temporales que hayas creado cuando ya no sean necesarias. No borres datos de origen.

| Ejecución | Indexar ambos (s) | Detectar (s) | Comparar (s) | Total (s) | Pico RSS (MiB) | Parejas verificadas |
|---|---:|---:|---:|---:|---:|---:|
| 1 | | | | | | |
| 2 | | | | | | |
| 3 | | | | | | |
| Mediana | | | | | | |

**Referencia histórica para consultar al final.** En el mismo Mac, la verificación local de 2.0.15 sin otras pruebas en paralelo registró una mediana de 5,670 s, 3,47 GiB de pico y 10.000 parejas correctas. Informa de los resultados nuevos aunque sean peores. Declara por separado la exactitud y el cumplimiento del umbral de 10 s.
