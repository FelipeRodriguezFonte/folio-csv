# Pruebas independientes de Folio CSV 2.0.12 en macOS

## Encargo para Gemini

Actúa como responsable de pruebas. Ejecuta los 30 casos de este documento y entrega un informe con evidencias. Prioriza P0, después P1 y finalmente P2. El objetivo principal es comprobar que Folio identifica exactamente 10.000 pedidos modificados entre dos CSV de 5 GB con las filas desordenadas y que la mediana del tiempo total del motor es inferior a 30 segundos.

Trabaja en local, sin subir archivos a terceros. No modifiques el código del producto, los originales ni la instalación. Usa una carpeta nueva para salidas. No cierres documentos con trabajo del usuario. Si no tienes acceso al Mac, a un archivo, al motor o a la interfaz, marca los casos afectados como **Bloqueados** e indica el motivo. Distingue siempre entre una ejecución real, una revisión del código y los resultados de referencia. Los resultados históricos no cuentan como pruebas ejecutadas.

## Preparación

- Proyecto en este Mac, `/Users/feliperodriguezfonte/dev/Visor-Csv`. Aplicación, `~/Applications/Folio CSV.app`. Comprueba la versión y anota macOS, CPU, RAM, espacio libre y aplicaciones con mucha carga.
- La carpeta del plan incluye `casos/` con CSV sintéticos UTF-8 separados por punto y coma. Usa la primera fila como cabecera. Los ficheros grandes y los dos de la incidencia original están en el proyecto local, fuera del ZIP.
- Flujo habitual en Folio. Abre A, espera a que termine la lectura y elige **Analizar → Comparar con otro archivo…**. Selecciona B o pulsa **Abrir segundo archivo…**. Comprueba los nombres y el sentido A → B antes de comparar.
- Por defecto, usa **Pedido**, **Completo · en disco**, **Distinguir mayúsculas** activo y todas las columnas de datos. Desactiva normalizaciones y tolerancias. Si un caso pide columnas concretas, pulsa **Desmarcar comparaciones** y marca solo esas. No selecciones Pedido como valor adicional.
- Registra recuentos en orden **añadidas / eliminadas / modificadas / sin cambios**. Un registro con varias celdas cambiadas cuenta una sola vez. La exportación genera una línea lógica por celda distinta. Lee las exportaciones con un parser CSV o TSV para conservar campos multilínea.

## P0 · Corrección y rendimiento

| ID | Pasos | Criterio de aceptación |
|---|---|---|
| 01 | Abre la app instalada y carga `casos/A.csv`. | Versión 2.0.12. Cinco registros y cuatro columnas. Se leen los acentos y los importes. |
| 02 | Compara `datos-prueba/Pedidos-copia2.csv` con `datos-prueba/Pedidos-copia2-copia.csv`. Espera la detección automática. Selecciona Cliente y Ciudad como valores. | La clave detectada es Pedido. **0 / 0 / 2 / 24.848**. Solo cambia Ciudad en PED-34850 y Cliente en PED-34844. Ningún desplazamiento masivo. |
| 03 | En esos archivos pulsa **Cambiar configuración**. Repite con solo Ciudad, solo Cliente y después solo Estado. | Una modificación, otra y cero, respectivamente. Comprueba las claves del caso 02. La selección anterior no contamina el resultado. |
| 04 | Compara `A.csv` con `B-orden.csv`. Repite invirtiendo el sentido. | **0 / 0 / 0 / 5** en ambos sentidos. El orden no altera la identidad. |
| 05 | Compara `A.csv` con `B-mixto.csv` y selecciona Pedido manualmente si hace falta. | **1 / 1 / 1 / 3**. Se añade P06, se elimina P04 y P03 cambia de Cádiz a Vigo y de Devuelto a Entregado. |
| 06 | Prepara la copia grande según el apartado siguiente. Abre el original y la copia en Folio. | Cada archivo tiene 34.379.765 registros y 17 columnas. La app selecciona el informe completo y reconoce Pedido sin intervención. |
| 07 | En la interfaz, compara original → copia grande solo por Ciudad y Estado, emparejando por Pedido. | **0 / 0 / 10.000 / 34.369.765**. Todos los cambios corresponden a Estado. Guarda captura con archivos, clave y totales. |
| 08 | Ejecuta el protocolo de medición tres veces con procesos independientes. | Las tres ejecuciones terminan sin errores y verifican las 10.000 parejas de posiciones. La mediana de la suma por ejecución es **menor de 30 s**, incluyendo indexación. Informa también del peor tiempo y del pico de RAM. |
| 09 | Vuelve al resultado del caso 07. Recorrido de páginas 1 → 50 → 100 → 1. Revisa PED-00004192 y PED-00006841 en la primera página. | 100 páginas de 100 diferencias. La última muestra 9.901–10.000. Las posiciones A/B de esos pedidos son 4.192/5.772.403 y 6.841/19.091.215. El estado nuevo es Revisado_TEST. |
| 10 | En **Todas**, exporta el informe grande completo en CSV y en TSV. Ejecuta el validador para ambos. | Cabeceras correctas. Exactamente 10.000 claves distintas y esperadas, sin repeticiones ni omisiones. Cada una aporta un cambio en Estado a Revisado_TEST. |
| 11 | Sin reabrir los CSV grandes, cambia la selección a solo Ciudad, luego a solo Estado y después a ambas. Cronometra cada comparación. | Respectivamente 0, 10.000 y 10.000 modificaciones. Siempre cero altas y bajas. Tras volver a ambas, el resultado coincide con el del caso 07. |
| 12 | Invierte los dos archivos grandes y compara otra vez por Pedido, Ciudad y Estado. | Mismos totales. Las posiciones A/B y los valores anterior y posterior se invierten. No reutiliza una correspondencia en sentido erróneo. |

### Cómo reproducir la medición de 5 GB

La prueba original mantiene A en su orden inicial y baraja B de forma global. La semilla es 20261229. De los 34.379.765 registros, uno conserva por azar su posición. Se cambia Estado en 10.000 pedidos distintos. El original ocupa 4.999.999.875 bytes y la copia 5.000.035.103. Emplea el mismo Mac y la misma versión para comparar tiempos.

En Terminal, desde el proyecto local, usa estos comandos. Si has descomprimido el plan en otro sitio, ajusta PLAN a su ruta absoluta. Revisa el script antes de ejecutarlo. Requiere Python 3, clang++, los auxiliares incluidos en este paquete y el motor compilado en `src-tauri/target/release/examples/bridge`. Comprueba que corresponde a 2.0.12 antes de atribuirle los tiempos. Si necesitas compilarlo desde el proyecto de esa versión, usa `cargo build --release --locked --manifest-path src-tauri/Cargo.toml --example bridge` antes de medir. El script pide 12 GiB libres como margen para crear los archivos de prueba.

```bash
cd /Users/feliperodriguezfonte/dev/Visor-Csv
PLAN="$PWD/docs/pruebas-2.0.12"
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
| 19 | Compara A y B-mayusculas solo por Ciudad. Activa y desactiva **Distinguir mayúsculas**. | Cinco modificaciones con distinción y cero al ignorar mayúsculas. Mantiene la tilde de Cádiz. |
| 20 | Compara texto-A y texto-B por Pedido. Exporta el resultado y léelo con un parser. | Tres registros por archivo. Solo cambia Estado en P02, de «primera» y «segunda» en dos líneas a «primera» y «tercera». Respeta comillas, acentos y separadores internos. |
| 21 | Durante una detección grande usa **Elegir manualmente** y establece una opción distinta. Espera al menos cinco segundos. | La sugerencia tardía no sobrescribe la elección. Si terminó antes del clic, repite y marca bloqueado si no logras interceptarla. |
| 22 | Cancela una comparación grande mientras progresa. Repite la comparación del caso 07. | Vuelve a un estado utilizable. No queda un informe parcial como definitivo. La repetición da los recuentos correctos. |
| 23 | En el caso 05 filtra Modificadas, Añadidas y Eliminadas. Exporta cada filtro. | Cada filtro contiene solo la clave y el tipo correspondientes. Modificadas contiene dos registros de datos, ambos de P03. |
| 24 | En el caso 07 copia la primera página como TSV y compárala con el archivo TSV completo. | El portapapeles contiene las 100 diferencias de esa página y el archivo contiene las 10.000. No confundir cabecera con registro. |

## P2 · Análisis, exportaciones y foco

| ID | Pasos | Criterio de aceptación |
|---|---|---|
| 25 | En A elige **Analizar → Agrupar por…**. Agrupa por Ciudad, calcula sobre Importe, exporta a CSV y vuelve a abrirlo. | Tres grupos. Madrid tiene 2 filas, suma 30 y media 15. Cádiz tiene 2, suma 70 y media 35. Oviedo tiene 1, suma y media 50. Total 150. Verifica también mínimos y máximos. |
| 26 | Repite con grupos-601 por Ciudad sobre Importe. Exporta CSV y copia TSV. | Ambos incluyen los 601 grupos, aunque solo se previsualicen 500. Cada grupo tiene una fila de importe 1. |
| 27 | Abre el original de 5 GB sin filtros. Agrupa por Ciudad y calcula sobre Importe. Exporta y reabre. | 36 grupos. La suma de la columna Filas es 34.379.765. Contrasta al menos tres grupos con la pantalla, permitiendo su redondeo visual. |
| 28 | En el buscador principal escribe carácter a carácter «Madrid», borra, escribe «14» y mueve el cursor al centro para insertar un dígito. Espera entre pulsaciones a que se actualice la tabla. | No hace falta volver a pulsar en el campo. Se mantienen el foco, el texto y la posición del cursor. |
| 29 | Repite la comprobación en la búsqueda de columnas, filtros, reemplazo, campos de comparación y editor SQL. En la página de diferencias escribe 100 de una vez y luego pulsa Ir. | Los campos editables retienen el foco y no se pierden letras ni números. Registra cada control por separado. |
| 30 | Ejecuta cinco ciclos de abrir, comparar, cambiar columnas y cerrar el informe y los archivos. Observa memoria y temporales antes y después. | Sin bloqueos ni informes cruzados. Registra la evolución de memoria y cualquier temporal persistente. Una cifra alta aislada no demuestra una fuga. |

## Informe que debes devolver

1. **Veredicto**. Indica si se verificaron los 10.000 cambios y si se logró una mediana inferior a 30 s. Si falta evidencia, marca el objetivo como no comprobado.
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

**Referencia histórica para contrastar al final.** La versión 2.0.11 tardó 150,76 s en una ejecución. En 2.0.12 se midieron 6,96 s, 6,27 s y 6,57 s, con mediana de 6,57 s y pico de 4,52 GiB. La caché del sistema y la carga del equipo pueden alterar los tiempos. El umbral de aceptación de 30 s se aplica únicamente al escenario definido en el caso 08.
