# Folio CSV

Aplicación de escritorio para explorar, filtrar y editar archivos delimitados de forma local. El motor está escrito en Rust. La interfaz utiliza Tauri, React y TypeScript.

![Tabla de Folio con el archivo de ejemplo](docs/tabla.png)

## Cómo abrir la aplicación

Este repositorio contiene el código fuente, las pruebas y los scripts de compilación. Para ejecutar la aplicación desde el código, sigue los pasos de [Desarrollo](#desarrollo). Si ya has generado los paquetes, están en la carpeta local `release/`.

- **macOS**. Descomprime `Folio-CSV-macOS-universal.zip`, arrastra `Folio CSV.app` a `~/Applications` y ábrela desde Finder. El paquete incluye Intel y Apple Silicon. Tiene firma local ad hoc y carece de notarización de Apple.
- **Windows x64**. Extrae `Folio-CSV-Windows-x64.zip` y abre `Folio CSV.exe`. Mantén `WebView2Loader.dll` junto al ejecutable. Hace falta el runtime de Microsoft Edge WebView2 en el equipo. El ejecutable carece de firma de editor. Se ha compilado desde macOS y revisado el contenido del paquete. Queda pendiente su ejecución real en Windows.

Folio se ejecuta desde una carpeta del usuario sin instalar servicios ni solicitar elevación. Las políticas del equipo pueden restringir la ejecución de aplicaciones externas. Los archivos que abras deben tener permisos de lectura y la carpeta de destino necesita permisos de escritura.

## Primeros pasos

1. Abre el ejemplo de 24.850 pedidos o arrastra uno o varios archivos a la ventana. También puedes pulsar **Abrir archivo**.
2. En la barra inferior puedes cambiar el separador, la codificación y el uso de la primera fila como cabecera. La detección automática examina el separador y distingue entre UTF-8, Windows-1252, UTF-16LE y UTF-16BE.
3. Usa el buscador para localizar una cadena en cualquier columna y **Reemplazar** (**⌘ H** / **Ctrl H**) para buscar y reemplazar texto o expresiones regulares con vista previa y un único Deshacer. El menú **Analizar** reúne **Agrupar por…** (resumen en paralelo con recuento, suma, promedio, mínimo, máximo, clic para filtrar, copia en TSV y exportación a CSV), **Buscar duplicados…** (vista previa, filtrado en tabla y eliminación atómica conservando la primera aparición), **Transformar columna…** (recorte, normalización de espacios, mayúsculas, minúsculas, tipo título y conversión decimal segura con vista previa y un único Deshacer) y **Comparar con otro archivo…** (por posición o por clave, con modo en disco para consultar y exportar todas las diferencias). **Filtros** permite combinar grupos mediante **Y** u **O**. La búsqueda se aplica junto con las reglas. **Ordenar** admite **varias columnas** (`Mayús + clic` en una cabecera para añadir otro criterio). Cada cabecera permite ordenar, filtrar, ver **estadísticas rápidas de columna**, **transformar columna**, **fijar columnas a la izquierda**, **reordenar** arrastrando o desde el menú, y ocultar. Selecciona un **rango de celdas** (`Mayús + clic`, arrastre o `Mayús + flechas`) para copiarlo en TSV y ver el recuento, la suma y la media en la barra inferior. Desde el menú contextual de fila puedes **copiar la fila o selección como JSON, Markdown o SQL `INSERT`**.
4. Abre **Guardar vista** para recordar la búsqueda, los grupos y el orden en este equipo. Las vistas se asocian a la ruta y las cabeceras. El programa guarda los criterios de esas vistas y las preferencias en el almacenamiento local de la aplicación.
5. Haz doble clic o pulsa Intro para editar. Confirma con Intro, añade un salto de línea con Mayús + Intro o cancela con Esc. Una esquina ámbar identifica las celdas que han cambiado. Con la recuperación activada, Folio conserva también una copia local de las ediciones pendientes.
6. **Guardar como** permite guardar el archivo completo en el orden original o la vista en el orden actual, con todas las columnas o solo las visibles. Elige **CSV** para conservar el separador, **TSV** para usar tabuladores, **Excel (.xlsx)**, **JSON** o **JSON Lines**. CSV y TSV admiten BOM UTF-8 opcional. La copia deja intacto el original.
7. Si la barra lateral está oculta, usa el icono del panel en la parte superior para acceder a los **archivos recientes** (hasta 10 en la barra lateral y 5 en la pantalla de inicio, con borrado individual o global desde la barra lateral), a las vistas, a los **16 temas visuales** (claro, papel, glaciar, alto contraste, oscuro, noche nórdica, grafito cálido, medianoche y, con la barra lateral en color, amanecer, latte, berenjena, dracula, nord, tokyo night, gruvbox y neón, además de automático) y a los atajos.

## Recuperación de sesión

Tras un cierre inesperado, elige **Recuperar sesión** para reabrir los originales. Folio recupera las ediciones confirmadas, incluidas las filas y columnas añadidas o eliminadas. Si coinciden las cabeceras, también restaura filtros, búsqueda, orden y distribución de columnas. No se recuperan el historial de deshacer, el archivo de ejemplo ni el texto que aún se estaba escribiendo en una celda.

La recuperación está activada de forma predeterminada. Se puede desactivar en **Preferencias**. Las rutas, los filtros y el formato se guardan en la aplicación. La carpeta local `recovery-v1` contiene archivos JSON sin cifrar con las ediciones y la estructura de la tabla. Pueden incluir información sensible. Cada operación confirmada actualiza la copia mediante un archivo temporal. Si falla la escritura, guarda una copia del documento antes de salir.

Guardar una copia completa elimina el respaldo pendiente. Exportar una parte mantiene el respaldo. Descartar la sesión, confirmar el cierre sin guardar o desactivar la recuperación elimina las copias activas. Si no se encuentra el original, Folio vuelve a ofrecer la recuperación al iniciar. Si cambia el original o la copia es incompatible, se indica la ruta de la copia apartada y no se aplican los cambios automáticamente.

## Cambios externos al guardar

Folio comprueba el original antes de elegir destino y de nuevo al terminar la escritura temporal. Si detecta una modificación o no puede acceder al original, cancela el guardado. También comprueba si el destino cambió durante la exportación y evita sobrescribir un archivo recién creado. Mantén abierta la pestaña con las ediciones mientras compruebas el conflicto. La detección usa tamaño y fechas del sistema de archivos y, en Unix, identidad del archivo y fecha de cambio de metadatos. No compara todos los bytes.

## Separadores y vista previa

En modo automático, la vista previa indica la confianza del separador según la regularidad de los registros y las comillas. Si hay otra interpretación con puntuación cercana, muestra el separador alternativo. Comprueba las columnas y elige el separador manualmente si hace falta. La confianza es orientativa y solo refleja la muestra analizada.

Pulsa el icono de la lupa junto a **Abrir archivo** o usa **⌘ Mayús O** en Mac y **Ctrl Mayús O** en Windows para revisar un archivo antes de indexarlo. También puedes pulsar el separador de la barra inferior de una tabla abierta. La apertura normal y el arrastre de archivos siguen usando la detección automática.

![Vista previa con un separador de varios caracteres](docs/vista-previa.png)

- **Detección automática** compara hasta 32 registros de la muestra. Reconoce coma, punto y coma, tabulador, barra vertical, dos puntos, almohadilla, virgulilla, espacios y las secuencias `||` y `::`. Los datos ambiguos pueden requerir una selección manual. Por ejemplo, dos barras juntas pueden representar una columna vacía o un solo separador doble.
- **Espacio simple** interpreta cada espacio como una separación y conserva los campos vacíos. **Uno o más espacios** agrupa los espacios consecutivos e ignora el relleno en los extremos. Rodea con comillas los textos con espacios y usa `""` para representar un campo vacío en el modo agrupado.
- **Personalizado** acepta uno o varios caracteres literales, como `<|>`, `%%` o `§`. Se respetan los espacios escritos. Las comillas dobles, los saltos de línea y el carácter nulo están reservados. El separador debe poder representarse en la codificación elegida.
- La vista previa se actualiza al cambiar el separador, la cabecera o la codificación. En los archivos de texto lee una muestra de hasta 128 KiB y enseña hasta seis filas y 48 columnas. Avisa si encuentra una sola columna, registros de anchura desigual o una fila que no cabe en la muestra. El lector respeta los separadores y saltos de línea dentro de las comillas.
- **Cancelar** conserva la tabla, los filtros y las ediciones. **Volver a leer** abre de nuevo el original con los ajustes elegidos y pide confirmación si se perderían cambios. Las copias se escriben en UTF-8 con el separador elegido. En el modo de espacios agrupados, la separación se normaliza a un espacio.

## Soporte de JSON, Excel, Parquet y Gzip

Folio abre archivos `.json` (arrays de objetos, contenedores de API como `{"total": 50, "data": [...]}` y objetos únicos) y `.jsonl` / `.ndjson` (un objeto JSON por línea), también en Windows-1252 y UTF-16LE/BE y comprimidos con gzip (`.gz`).

- **Gzip (`.csv.gz`, `.tsv.gz`, `.json.gz`, `.jsonl.gz`)**: detección por cabecera mágica, vista previa de la muestra descomprimida y lectura por bloques de hasta 8 GiB descomprimidos por archivo, sumando todos los miembros. La apertura usa espacio temporal en disco. Puedes cancelarla desde el aviso de apertura.
- **Excel** admite .xlsx, .xlsm, .xlsb, .xls y .ods. La vista previa lee la primera hoja con datos y permite elegir otra o desactivar la cabecera. La exportación a .xlsx conserva las filas vacías finales y guarda como texto los códigos con ceros a la izquierda y los números con más de 15 dígitos significativos. Excel admite hasta 1.048.576 filas, incluida la cabecera, y 16.384 columnas. Al abrir o previsualizar XLSX y XLSM, Folio limita el rectángulo de datos a 8.000.000 de celdas, incluidos los huecos interiores. El formato por sí solo no añade filas al final. Las nuevas exportaciones XLSX de Folio registran la última fila en el nombre definido `_FolioExportRows` para recuperar las filas vacías intencionadas.
- **Apache Parquet (`.parquet`)**: lectura nativa de archivos Parquet (Snappy, Brotli, Gzip, LZ4) con vista previa, filtros, agrupación y exportación a CSV, Excel o JSON. Los archivos con compresión Zstd muestran un aviso explícito.

- En la vista previa, **JSON (array o respuesta de API)** extrae los registros de la lista de objetos. Si un pedido contiene una lista de productos, elige **JSON (objeto completo)** para conservar además el identificador, la moneda y los demás campos del pedido. Para un registro por línea elige **JSON Lines**.
- En **Abrir con vista previa**, elige una **Profundidad del JSON** de 1 a 8 niveles. Con los 3 niveles predeterminados, `envio.direccion.detalle` ocupa una sola celda. Con 4, puedes filtrar por `envio.direccion.detalle.planta` y `envio.direccion.detalle.puerta` por separado. Con 1, solo se muestran las claves del primer nivel. Las listas y los objetos más profundos se conservan como texto JSON compacto.
- Si un registro de JSON Lines es incorrecto, Folio indica la línea y la columna del error en el archivo, contando también las líneas en blanco.
- La lectura en streaming descubre todas las columnas presentes en el archivo (incluidas claves tardías) y reutiliza el mismo motor paralelo de filtros, ordenación, edición y estadísticas.
- Al exportar a JSON o JSON Lines, las celdas vacías se convierten en null. Se conservan como texto los valores CSV que parecen booleanos, objetos o listas, la notación científica y los decimales que perderían precisión. Al reexportar una fuente JSON se interpretan los booleanos, objetos y listas. Los códigos con ceros iniciales se mantienen como texto. Las cabeceras repetidas reciben sufijos únicos. Si al aplanar coinciden una ruta anidada y una clave literal con puntos, se usa una barra inversa para distinguir el punto literal.

## Límites de selección y análisis

- **Copiar un rango** recupera los valores completos aunque estén fuera de la pantalla. Se admiten hasta 5.000 celdas por rango y hasta 32 MiB por solicitud de valores al motor. Si se supera un límite, Folio avisa y evita una copia incompleta. Si el resumen indica «parcial», la suma y la media solo incluyen las celdas que se han podido leer.
- En **Agrupar por**, elige las columnas y pulsa **Calcular**. El diálogo muestra hasta 500 grupos y permite guardar hasta 50.000 con **Exportar CSV** o copiarlos con **Copiar TSV**. Si hay más, el aviso indica que se han omitido grupos. Las cifras de cada grupo incluido corresponden a todas sus filas. Al pulsar un grupo se respeta la distinción de mayúsculas y el ámbito del cálculo.
- **Solo duplicados** mantiene la ordenación de la vista. Cierra la etiqueta para volver a la consulta anterior. Editar o cambiar de consulta también cierra esta vista temporal. Se admiten hasta 500.000 claves y se pueden eliminar hasta 200.000 filas por operación.
- **Reemplazar** y **Transformar columna** admiten hasta 200.000 cambios de celda por operación. Las estadísticas de columna cuentan hasta 100.000 valores distintos.

## Comparar archivos sin conexión

Desde el archivo original (A), elige **Analizar → Comparar con otro archivo…**. Selecciona la nueva versión (B) entre los archivos abiertos o ábrela desde el comparador. Usa **Cambiar configuración** para ajustar la comparación sin volver a elegir los archivos. Las altas corresponden al segundo archivo y las bajas al primero. La comparación incluye las ediciones pendientes de ambos documentos y utiliza todas las filas, aunque haya filtros activos.

| Modo | Cuándo usarlo | Resultados |
| --- | --- | --- |
| **Rápido** | Para obtener los totales y una muestra. Por clave admite hasta 200.000 filas en el primer documento. | Muestra hasta 500 diferencias. |
| **Completo · en disco** | Para comparar sin un máximo fijo de filas o revisar todas las diferencias. Se selecciona automáticamente cuando alguno de los documentos supera 200.000 filas. | Permite recorrer el informe completo en páginas de 100 diferencias, saltar a una página y exportar el informe o el filtro activo. |

Folio busca una clave sin vacíos ni duplicados en ambos archivos, aunque las filas estén en distinto orden. Revisa hasta 12 columnas comunes, con prioridad para identificadores y sin límite fijo de filas. Si las claves están ordenadas de forma ascendente, las verifica en una pasada. Si el desorden queda dentro de cada bloque, puede ordenar sus claves en memoria. Si las claves se cruzan entre bloques, puede ordenarlas en paralelo en memoria o usar archivos temporales. Puedes interrumpir la detección con **Elegir manualmente**. Los identificadores reconocidos requieren un 80 % de coincidencias respecto al archivo mayor. Para las demás columnas exige coincidencia total. Revisa la sugerencia en **Emparejar por**. Si no encuentra una clave, avisa y propone comparar por posición. Selecciona los campos directamente en **Columnas a comparar**. Por ejemplo, identifica cada fila por **Pedido** y compara **Cliente** y **Ciudad**. Si la clave se repite, una edición puede desplazar las coincidencias. Cuando hay altas y bajas con igual número de filas (hasta 200.000), Folio revisa las columnas comparadas fuera de la clave hasta encontrar una única, completa y coincidente fila por fila.

Desde la versión 2.0.11, el motor verifica en paralelo bloques de 8.192 filas cuando los dos archivos tienen la misma longitud y una clave simple. Comprueba la unicidad dentro de cada bloque y entre bloques. Si coinciden las claves, puede omitir el análisis de las filas idénticas y comprobar las demás con las reglas elegidas. Si esta vía no es aplicable, Folio comprueba si puede reutilizar la correspondencia calculada durante la detección o recurre al método general en disco.

Prueba local con dos CSV de 4.999.999.875 bytes y 34.379.765 filas cada uno. Se modificaron **Estado** en la primera fila y **Ciudad** en la última. Se usó el motor compilado en modo release con procesos nuevos, sin vaciar la caché del sistema. Los tiempos se miden por separado. La versión anterior se ejecutó una vez por caso y para la nueva se indica la mediana de tres ejecuciones.

| Operación | 2.0.10 | 2.0.11 |
| --- | ---: | ---: |
| Indexar ambos CSV | 3,273 s | 2,771 s |
| Detectar Pedido | 20,397 s | 0,252 s |
| Comparar Estado y Ciudad en disco | 74,833 s | 0,253 s |
| Detectar Pedido al intercambiar los dos primeros identificadores | 51,225 s | 0,249 s |

En todas las comparaciones se detectaron las dos modificaciones y 34.379.763 filas sin cambios. El máximo de memoria residente observado al muestrear el proceso cada 200 ms pasó de 173 a 267 MiB. Los tiempos dependen de la caché, el almacenamiento y la distribución de las claves. Una ejecución adicional con una copia escrita de forma independiente tardó 0,262 s en detectar la clave y 0,256 s en comparar.

#### Archivos con filas desordenadas (2.0.12)

Cuando las claves se cruzan entre bloques, Folio ordena las de ambos archivos en paralelo y verifica que coincidan todas y sean únicas. Guarda para cada fila del segundo archivo su posición en el primero y su orden por clave. Puede reutilizar esta información al cambiar las columnas comparadas. Lee el primer archivo por partes y recorre el segundo una vez por cada parte. Si dos filas tienen bytes distintos, aplica las reglas de comparación a las columnas elegidas.

Esta optimización requiere dos archivos con el mismo número de registros, sin ediciones pendientes y con una clave simple sin comillas de hasta 16 bytes. Se usa con el índice de longitudes disponible, separador simple, columnas en las mismas posiciones, distinción de mayúsculas y sin normalización de claves. Si no se cumplen las condiciones, si el índice no cabe en memoria o si hay más de 100.000 pares con bytes distintos, sigue disponible la comparación general. En macOS y Linux se reserva para los datos de trabajo hasta una octava parte de la RAM física, con un máximo de 3 GiB. La memoria residente del proceso incluye también los índices de los documentos y las asignaciones del sistema.

Prueba local con 34.379.765 registros por CSV (5 GB cada uno), una copia barajada con semilla 20261229 y 10.000 cambios en **Estado**. Se detectó **Pedido** y se compararon **Ciudad** y **Estado**. El motor se ejecutó en modo release en procesos nuevos sin vaciar la caché del sistema. Se contrastaron las posiciones de los 10.000 cambios con la lista de modificaciones. Quedaron 34.369.765 filas sin cambios, sin altas ni bajas.

| Ejecución | Indexar ambos | Detectar clave | Comparar | Total |
| --- | ---: | ---: | ---: | ---: |
| 2.0.11 | 2,979 s | 63,461 s | 84,325 s | 150,764 s |
| 2.0.12 · 1 | 4,039 s | 1,196 s | 1,723 s | 6,958 s |
| 2.0.12 · 2 | 3,316 s | 1,266 s | 1,691 s | 6,272 s |
| 2.0.12 · 3 | 3,421 s | 1,709 s | 1,439 s | 6,569 s |

La mediana de los tiempos totales de la versión 2.0.12 fue de 6,57 s. El máximo de memoria residente observado al muestrear cada 200 ms pasó de 194 MiB a 4,52 GiB. La exportación y la verificación posterior de los resultados quedan fuera de estos tiempos.

**Emparejar por posición** compara las filas en el orden de cada documento. **Emparejar por clave** compara la primera aparición de cada clave con la primera del otro archivo, la segunda con la segunda y así sucesivamente. Cuando necesita ordenar en disco, Folio ordena bloques temporales por clave y los combina manteniendo ese orden de aparición. Desde 2.0.14, la detección de clave, la interfaz y el motor reservan primero todas las cabeceras idénticas. Después emparejan las restantes sin distinguir mayúsculas. Las cabeceras repetidas se asignan por orden de aparición, sin reutilizar destinos. Las parejas manuales tienen prioridad. **Distinguir mayúsculas en los valores** afecta a los datos y a los valores de la clave. Las columnas comunes se emparejan por nombre y aparición. Las exclusivas de cada archivo se indican por separado.

En ambos modos, **Exportar todo a CSV** y **Exportar filtro a CSV** incluyen todas las diferencias del ámbito elegido, incluso las que quedan fuera de la muestra. Se guarda una línea por celda con tipo, clave, columna, antes y después. En modo rápido se genera un informe temporal completo al exportar.

En el modo en disco, **Todas**, **Modificadas**, **Añadidas** y **Eliminadas** filtran el informe completo. **Copiar página TSV** copia solo lo que muestra la página. **Exportar todo a TSV** y **Exportar filtro a TSV** escriben una línea por celda distinta, con tipo, clave, columna, valor anterior y valor posterior. Las altas o bajas completamente vacías conservan una línea propia. Por eso el TSV puede tener más líneas que el contador de filas modificadas.

El proceso es local y admite cancelación. Prevé espacio libre en el volumen temporal del sistema para la ordenación y el informe, y en el destino para la exportación. El espacio necesario depende de las columnas comunes y del número y tamaño de los cambios. Al cancelar una comparación o cerrar su informe, Folio elimina los temporales. Si quieres conservar el resultado, expórtalo antes de cambiar los criterios o cerrar la ventana.

Desde 2.0.15, al comparar archivos, las cabeceras repetidas indican su posición empezando por 1. Si falla la lectura del segundo archivo, puedes elegir otro en el mismo diálogo. Desde 2.0.16, las exportaciones CSV y TSV de diferencias y la copia al portapapeles incluyen la posición de las cabeceras repetidas. La agrupación, las estadísticas, las tablas dinámicas y las funciones SQL SUM y AVG acumulan en unidades enteras los valores que se pueden representar exactamente a escala de seis decimales dentro del rango admitido. Para el resto usan suma compensada. El resultado final sigue siendo de coma flotante.

Desde 2.0.17, el aviso de columnas excluidas y las listas de columnas exclusivas también desambiguan cabeceras repetidas por posición (por ejemplo, `Valor (columna 1)`). Cuando un duplicado solo existe en el segundo archivo o cambia de posición, la etiqueta muestra el cruce explícito (`Valor → Valor (columna 3)`). El formato numérico español de agrupaciones, estadísticas, tablas dinámicas y barra de selección está unificado mediante `src/numberFormat.ts` sin saltos en 0,0001 y con el valor exacto en el tooltip. Además, el motor alineado y el índice de permutaciones admiten comparaciones sin distinguir mayúsculas y minúsculas (con ruta rápida ASCII sin asignaciones, soporte Unicode compatible, detección segura de colisiones y caída al algoritmo externo cuando procede).

Desde 2.0.18, la omisión rápida `eq_ignore_ascii_case` se desactiva cuando el separador es alfabético (por ejemplo, `X` o `x`) para evitar falsos negativos si cambian las posiciones de campo. La invariancia de orden sin mayúsculas se calcula en la misma pasada de indexación de claves. El formateador `src/numberFormat.ts` elimina el redondeo previo `toPrecision(15)` para conservar todos los dígitos representables y evitar mostrar `Number.MAX_VALUE` como infinito. Las etiquetas de columnas resuelven colisiones contra cabeceras literales que ya terminan en `(columna N)`.

Desde 2.0.19, `resolve_cell_labels` garantiza la unicidad del conjunto final de etiquetas de comparación **después** de componer el formato `A → B` (incluyendo emparejamientos automáticos, manuales y colisiones encadenadas con flecha), preservando intactas las cabeceras literales. Además, `folio-cli diff -o <salida>` exporta CSV real separado por comas cuando la extensión es `.csv` y TSV cuando es `.tsv` u otra. En `aligned/permutation.rs`, la clasificación de mayúsculas/minúsculas usa una tabla sin ramas calculada solo en el primer archivo y separa la ruta caliente con distinción de mayúsculas de la ruta con plegado ASCII.

Desde 2.0.20, la autodetección de separadores evalúa hasta 64 registros lógicos completos usando consistencia proporcional, alineación con la primera fila y validez RFC-4180 de comillas, evitando que un separador erróneo gane al fragmentar campos o cabeceras multilínea. Los empates exactos se resuelven de forma determinista por prioridad convencional (`, > ; > \t > | > : > # > ~ > espacio literal > espacios agrupados`), y las muestras truncadas al límite de 128 KiB no penalizan el último registro incompleto. El separador explícito prevalece siempre sobre la autodetección, y `folio-cli diff` incorpora `--separator`, `--separator-a` y `--separator-b` (con `\t` para tabulador) para comparar archivos con separadores distintos.

Al cerrar cualquiera de los documentos o iniciar una nueva detección que comparte uno de ellos se descarta la correspondencia anterior. El motor conserva una sola pareja y limita a 1,5 GiB la ventana de datos del primer archivo. La memoria residente del proceso puede superar ese tamaño. **Copiar página TSV** y **Copiar TSV** utilizan las mismas cinco columnas que la exportación, con una línea lógica por celda distinta.

### Opciones avanzadas y comparación visual (1.2.0)

El panel **Opciones avanzadas** del comparador permite:

- **Emparejar o excluir columnas manualmente**, manteniendo siempre visibles en el resumen las columnas comunes excluidas (`Excluidas:`) separadas de las exclusivas de cada archivo.
- **Claves compuestas** (varias columnas concatenadas con longitud codificada para evitar colisiones).
- **Normalización opcional** al comparar valores y claves: ignorar espacios, ignorar acentos Unicode e igualar formatos de fecha (ISO y `DD/MM/AAAA`) y decimales (coma o punto, manteniendo intactos los códigos con ceros iniciales).
- **Tolerancias numéricas** absoluta y porcentual sobre el valor de origen (nunca aplicadas a las claves ni a enteros de más de 15 dígitos significativos).
- **Configuraciones locales guardadas** por esquema en este equipo para reutilizar mapeos, claves, normalización, tolerancias y modo.
- **Comparación visual lado a lado** con resaltado inline de tramos distintos en valores modificados (`del`/`ins`), vista de fila completa y salto directo a la fila exacta de A o B cuando el documento destino no tiene filtros ni ordenación activos.
- **Plan de conciliación JSONL (`A → B`)** desde el modo en disco, con acciones `insert`, `update` y `delete`, posiciones originales y valores completos sin escapar.

### Prueba del comparador con 5 GB

En una ejecución local de Folio 1.1.0, el motor abrió el mismo CSV de 5 GB como dos documentos independientes y cambió en memoria la ciudad del último pedido en el segundo. La comparación en disco por la columna `Pedido` procesó 34.379.765 filas por lado. Identificó una única modificación en `PED-34379765`, 34.379.764 filas iguales y ninguna alta o baja. La apertura, la comparación y el cierre duraron en conjunto 199 segundos. El proceso del motor alcanzó 144,5 MiB de memoria residente y liberó los archivos temporales al cerrar el informe. Son mediciones de esa ejecución.

## JOIN, unión y división de archivos (1.3.0)

Desde el menú **Analizar** puedes combinar y dividir archivos abiertos sin salir de Folio y manteniendo las ediciones pendientes en memoria:

- **Combinar (JOIN)…**: admite `INNER`, `LEFT`, `RIGHT`, `FULL` y `Anti-JOIN` (solo filas de A sin coincidencia) por una o varias columnas clave con framing por longitud para evitar colisiones. Incluye recorte de espacios, distinción de mayúsculas, selección de columnas de B, sufijo único en colisiones y exportación atómica en CSV o TSV (con BOM opcional). Usa índice hash en memoria cuando B tiene hasta 100.000 filas en `INNER`/`LEFT`/`Anti-JOIN`, y ordenación externa en disco para `RIGHT`/`FULL` o tablas mayores (límite de seguridad de 50.000 filas repetidas por clave en B).
- **Unir archivos…**: apila verticalmente dos o más archivos abiertos en el orden elegido. Modos **Unión** (todas las columnas), **Intersección** (solo columnas comunes, listando explícitamente las columnas omitidas) y **Por posición**. Permite añadir una columna de archivo origen (desambiguada si colisiona), deduplicar filas exactas (hasta 500.000 claves únicas) y respetar solo las filas visibles.
- **Dividir archivo…**: divide un archivo (completo o vista filtrada) **por número de filas**, **en N partes iguales** (hasta 1.000 archivos) o **por valor de columna** (hasta 500 valores distintos, con pool acotado de 64 descriptores). Sanitiza nombres en una sola pasada (traversal, caracteres reservados, nombres reservados de Windows, longitud máxima de 64 caracteres y desambiguación insensible a mayúsculas para macOS/Windows), rechaza enlaces simbólicos y valida todos los destinos antes de mover ningún archivo desde la carpeta temporal de staging.

## Integridad de los datos en 2.0.26

- Una conversión a JSON, JSONL, TSV o Excel y una exportación parcial conservan la recuperación de las ediciones del original. Solo la copia CSV completa sin filtros ni selección de columnas la da por guardada.
- La vista previa de tabla dinámica agrupa el resto en «Otros» cuando dispone de todos los grupos. La exportación incluye todos los grupos individuales y se detiene si supera los límites de 100.000 grupos de filas, 2.000 de columnas o 10 millones de celdas de la matriz.
- La evidencia de separador de millares por coma pertenece a la columna de origen y se comparte de forma coherente entre estadísticas, ordenación y exportación XLSX, con independencia de los filtros activos. Una coma aislada sigue siendo decimal.
- Las claves vacías de una unión no emparejan filas. SQL distingue identificadores con ceros iniciales de números y extrae las fechas con zona en UTC. Las recetas distinguen mayúsculas al eliminar duplicados, también las recetas v1 sin el campo `caseSensitive` (ahora se interpreta como `true`). Desmarca la casilla para recuperar la comparación anterior.
- Si el separador doble podría representar columnas vacías, la vista previa también propone el separador sencillo. Selecciona manualmente el formato que corresponde a tus datos.

## Auditoría y calidad de datos

Desde la versión 2.0.24, al analizar un archivo delimitado completo, Folio realiza una lectura adicional del original sin aplicar las ediciones pendientes. Usa la cabecera o, si no hay cabecera, el primer registro como referencia para contar campos. Indica cuántos registros tienen campos de más, campos de menos o comillas incorrectas. Una comilla sin cerrar puede reunir varias líneas en un solo registro.

En la versión 2.0.25, **Exportar incidencias de estructura (CSV)** vuelve a leer el original completo y guarda una fila por registro afectado, sin límite de ejemplos. Incluye la línea física inicial, si es cabecera, los campos esperados y encontrados, la diferencia (encontrados menos esperados) y el tipo de error de comillas. No copia los valores de las celdas. La CLI permite obtener este CSV sin calcular el perfil de columnas. Si no hay anomalías, solo escribe la cabecera.

Los primeros 12 ejemplos indican la línea física inicial sin mostrar el contenido de las celdas. El informe JSON conserva los ejemplos y las exportaciones CSV y TSV incluyen los recuentos generales. Esta comprobación es independiente de la puntuación de calidad y se omite al analizar una vista filtrada.

Desde **Analizar → Auditoría y calidad…** puedes perfilar la salud del archivo completo o de la vista filtrada actual y validar reglas declarativas:

- **Perfil de calidad**: infiere el tipo de cada columna (`entero`, `número`, `fecha`, `booleano`, `email`, `URL`, `UUID`, `texto`, `mixto` o `vacía`, preservando los códigos con cero inicial como texto), detecta posibles claves únicas (`PK`), calcula vacíos y únicos (con límite de memoria acotado por columna entre 2.000 y 50.000 valores), espacios en extremos, caracteres de control e invisibles (`\u200B`, BOM, etc.), inconsistencias de mayúsculas/minúsculas, valores mixtos y atípicos numéricos (Welford `|z| > 3` con al menos 10 valores). Calcula un índice de **Salud (0–100)**, muestra hasta 10 ejemplos por columna con salto directo a la fila, permite filtrar vacíos y exporta el informe de forma atómica en **CSV**, **TSV** o **JSON**.
- **Reglas de validación**: admite reglas `no vacío`, `valor único` (hasta 500.000 claves con aviso explícito), `tipo de dato`, `rango` (numérico o fecha), `longitud` (en caracteres Unicode), `expresión regular` y `valores permitidos` (lista separada por `|` con escape en una sola pasada). Permite guardar perfiles locales por esquema en este equipo, muestra las primeras 500 incidencias con salto a la fila y exporta el listado completo (sin límite de 500) en **CSV**, **TSV** o **JSON** rechazando enlaces simbólicos y archivos abiertos.

## Fórmulas y transformaciones avanzadas (1.5.0)

Desde **Analizar → Fórmulas y columnas…** puedes crear columnas calculadas y aplicar transformaciones estructurales con vista previa y **un único Deshacer atómico** (`Mutation::Batch`, límite de 200.000 celdas modificadas por operación):

- **Motor de fórmulas**: parser propio de descenso recursivo con profundidad acotada (`64`), referencias `[Columna]` (con escape `\]` y `\\`), operadores aritméticos, de comparación, `&` y lógicos (`AND`/`OR`/`NOT`), y funciones de matemáticas (`ABS`, `ROUND`, `FLOOR`, `CEIL`, `MIN`, `MAX`, `POW`, `SQRT`, `NUM`), texto (`LEN`, `UPPER`, `LOWER`, `TITLE`, `TRIM`, `CONCAT`, `LEFT`, `RIGHT`, `MID`, `REPLACE`, `CONTAINS`, `STARTSWITH`, `ENDSWITH`, `SPLIT_PART`, `REGEX_EXTRACT`, `TEXT`), lógica (`IF` perezoso, `IFERROR`, `COALESCE`, `ISBLANK`, `ISNUMBER`), fechas (`YEAR`, `MONTH`, `DAY`, `DATE_DIFF`, `FORMAT_DATE` en una sola pasada) y `ROW()`. Los errores no capturados escriben `#ERROR` y se reportan explícitamente en el resumen.
- **Comparación de celdas**. Los identificadores `001` y `1` son distintos. Para comparar su valor numérico, usa `NUM([Código]) = 1`. Las comparaciones directas de decimales escritos en las celdas conservan los dígitos de los enteros largos. Las operaciones aritméticas y los literales numéricos usan coma flotante de 64 bits.
- **Dividir columna**: por separador literal o regex hasta 20 partes, conservando cualquier resto íntegro en la última columna (con aviso `overflowRows`), recorte opcional y opción de eliminar la columna original en el mismo Deshacer.
- **Combinar columnas**: concatena dos o más columnas con separador configurable, omisión opcional de vacíos y eliminación atómica de las columnas originales.
- **Rellenar huecos**: hacia abajo (`forward-fill`), hacia arriba (`backward-fill`) o con un valor fijo, opcionalmente sobre la vista filtrada actual.
- **Extraer regex**: crea una columna nueva con un grupo de captura validado y un valor alternativo para las filas sin coincidencia.

## Automatización y recetas (1.6.0)

Desde **Analizar → Automatización y recetas…** puedes encadenar hasta 50 pasos reutilizables, guardarlos localmente o en archivos `.json` portables (máximo 1 MiB) y ejecutarlos sobre el documento activo o por lotes:

- **11 tipos de paso**: transformar columna, buscar y reemplazar, eliminar duplicados, fórmula, dividir columna, combinar columnas, rellenar huecos, extraer regex, conservar filas por filtro (límite 200.000 eliminaciones), añadir columna y eliminar columna.
- **Validación de esquema previa**. Si la receta divide columnas, Folio simula los pasos hasta la última división en una copia aislada de los datos editados. Así puede comprobar los nombres reales de las columnas resultantes sin modificar el documento ni su historial. El máximo de partes es un límite y cada división crea al menos dos columnas.
- **Ejecución atómica con un único Deshacer**: si algún paso falla, revierte automáticamente todos los pasos previos; si termina bien, colapsa el flujo completo en una sola entrada de Deshacer/Rehacer.
- **Ejecución por lotes**: procesa hasta 200 archivos en una carpeta de salida (CSV, TSV, Excel `.xlsx`, JSON o JSON Lines, con sufijo y BOM opcional), desambiguando nombres sin distinguir mayúsculas, rechazando enlaces simbólicos y respetando archivos existentes si no se activa «Sobrescribir».

## Tablas dinámicas y gráficos (1.7.0)

Desde **Analizar → Tablas dinámicas y gráficos…** puedes cruzar datos en matrices 1D/2D y generar gráficos SVG locales sin enviar datos fuera del equipo:

- **Tabla dinámica**: filas, columnas opcionales, agregaciones (`recuento`, `no vacíos`, `suma`, `promedio` ponderado exacto, `mínimo`, `máximo`), ordenación, vista filtrada opcional, límites explícitos (`top_rows` / `top_cols`, hasta 500×50) con agrupación explícita de excedentes en **«Otros»**, clic para filtrar la tabla principal, copia TSV y exportación atómica CSV/TSV.
- **Totales de la tabla dinámica**. El detalle conserva hasta 100.000 claves de fila. El total general y los totales por columna incluyen todas las filas de la entrada seleccionada, incluso las que exceden ese límite.
- **Gráficos SVG interactivos**: **barras**, **líneas** (con orden cronológico real para fechas ISO y `DD/MM/AAAA`), **sectores** (rechaza valores negativos y agrupa los excedentes de recuento y suma cuando aportan un valor positivo), **histograma** (intervalos iguales y conteo de filas omitidas) y **dispersión** (correlación de Pearson `r` exacta sobre todos los pares válidos y muestreo determinístico para el dibujo). Permite filtrar al hacer clic en barras o sectores y exportar el gráfico como **SVG** validado. Si una categoría se llama «Otros», se puede filtrar como cualquier otra. El sector agrupado se identifica por separado y queda fuera del filtro por clic. La exportación acepta los elementos y atributos estáticos que genera Folio y conserva las etiquetas de texto, incluidas las que contienen signos de igualdad.

## Motor SQL integrado y CLI `folio-cli` (2.0.0)

Desde **Analizar → Consola SQL…** puedes ejecutar consultas `SELECT` de solo lectura sobre uno o varios archivos abiertos (respetando ediciones pendientes en memoria):

- Pulsa **Ayuda SQL** para elegir una tabla abierta y una columna. Puedes filtrar, buscar texto, localizar celdas vacías, ordenar o contar por valor. **Usar consulta** lleva la propuesta al editor. Revísala y pulsa **Ejecutar**.
- Para filtrar una columna JSON con puntos, escribe por ejemplo `SELECT * FROM "pedidos_1m" WHERE "cliente.comunidad" = 'Madrid'`. El nombre después de `FROM` es el alias que aparece junto al archivo. Si colocas una columna en lugar de la tabla al escribir un filtro de igualdad, Folio propone la corrección cuando identifica una única tabla.
- El motor SQL admite hasta **500.000 filas por tabla**, incluso con `LIMIT`. Si el archivo activo supera ese tamaño, selecciona **Es igual a** en **Ayuda SQL** y pulsa **Filtrar en la tabla** para añadir una coincidencia exacta a los filtros actuales. Para consultar el resultado con SQL, guarda la vista filtrada y abre el archivo resultante.
- **Dialecto soportado**: `SELECT [DISTINCT]`, `FROM`, `INNER` / `LEFT` / `RIGHT` / `FULL [OUTER] JOIN ... ON` (hash join automático para igualdades y nested-loop acotado para condiciones generales), `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY` (por alias, ordinal 1-based o expresión; `NULL` al final en `ASC`), `LIMIT` y `OFFSET`.
- **Expresiones y funciones**: `AND`/`OR`/`NOT`, `=`, `!=`/`<>`, `<`, `<=`, `>`, `>=`, `IS [NOT] NULL`, `[NOT] LIKE`/`ILIKE` (iterativo `O(n·m)` sin backtracking exponencial), `[NOT] IN`, `[NOT] BETWEEN`, `||`, aritmética con coma decimal española, `CASE WHEN`, agregados (`COUNT(*)`, `COUNT(col)`, `COUNT(DISTINCT col)`, `SUM`, `AVG`, `MIN`, `MAX`) y funciones escalares (`LOWER`, `UPPER`, `TRIM`, `LEN`/`LENGTH`, `COALESCE`, `IF`, `ROUND`, `ABS`, `FLOOR`, `CEIL`, `CONCAT`, `SUBSTR`/`SUBSTRING` Unicode, `REPLACE`, `YEAR`, `MONTH`, `DAY`).
- Folio valida los nombres de las funciones SQL y el número de argumentos antes de evaluar las filas, incluso si el filtro deja el resultado vacío.
- **Comparaciones mixtas**. Al comparar con un número, Folio convierte el texto numérico y ordena el resto del texto después de los números. Así, `'abc' != 10` y `'abc' > 10` son verdaderos. Una celda vacía se interpreta como `NULL` y se comprueba con `IS NULL`. Si la lista de `NOT IN` contiene `NULL`, una fila sin coincidencias da un resultado desconocido y queda fuera de `WHERE`.
- **Seguridad y límites**: rechaza sentencias de escritura/DDL (`INSERT`, `UPDATE`, `DELETE`, `DROP`, `ALTER`, `CREATE`, etc.), múltiples sentencias, columnas ambiguas en `JOIN`, profundidad > 64 y enlaces simbólicos en exportación. La interfaz muestra hasta 5.000 filas con aviso explícito; la exportación **CSV / TSV / JSON / JSON Lines** guarda el 100% de las filas de forma atómica.

### Destinos de exportación

En `convert`, `recipe` y la ejecución por lotes, la salida CSV usa coma y la salida TSV usa tabulador, incluso cuando el archivo de entrada tiene otro separador. Para conservar el separador original, usa **Guardar como → CSV** en la aplicación. En `split --column`, se busca primero el nombre exacto y después se comparan las letras sin distinguir mayúsculas y minúsculas, incluidas las acentuadas. Si hay varias coincidencias, indica el nombre exacto.

Puedes indicar un nombre relativo como `salida.csv`. Folio comprueba el archivo de destino y las carpetas de la ruta. Rechaza enlaces simbólicos en la ruta y protege los archivos de entrada incluso si el destino es un enlace físico al mismo archivo. En macOS admite los alias del sistema `/tmp`, `/var` y `/etc` cuando apuntan a sus ubicaciones habituales en `/private`. En lotes y divisiones distingue los nombres que colisionarían por mayúsculas o por la representación Unicode de los acentos mediante sufijos numéricos.

### Uso de `folio-cli`

El binario `folio-cli` se compila junto al proyecto sin dependencias adicionales (`cargo build --locked --release --manifest-path src-tauri/Cargo.toml --bin folio-cli`):

```sh
folio-cli info datos.csv --json
folio-cli sql -i ventas.csv --as v -i clientes.csv --as c \
  --query "SELECT v.id, c.nombre, v.total FROM v INNER JOIN c ON v.cliente = c.id" \
  -o cruce.csv
folio-cli diff anterior.csv actual.csv --key Pedido --separator-a ";" --separator-b "," --json -o diferencias.tsv
folio-cli audit datos.csv --json -o auditoria.json
folio-cli audit datos.csv --structure -o incidencias.csv
folio-cli recipe limpieza.json datos.csv -o limpio.xlsx
folio-cli convert datos.parquet -o datos.csv
folio-cli split datos.csv -d salida --rows 10000
```

Códigos de salida: `0` éxito, `1` error de ejecución o archivo (incluyendo rechazo de enlaces simbólicos o sobrescritura de un archivo de entrada), `2` argumentos no válidos.

## Editar filas, columnas y celdas

- **Añadir → Añadir fila** permite elegir la posición en el archivo, rellenar los campos o dejarlos en blanco. En tablas anchas puedes buscar un campo por nombre. Si una fila nueva queda fuera del filtro, Folio te avisa.
- Pulsa el **número de fila** o haz clic derecho en una celda para editar varios campos a la vez, insertar una fila encima o debajo, o eliminar la fila. El número corresponde a la posición actual en el archivo antes de filtrar y ordenar. El salto de la barra inferior usa la posición en el resultado visible.
- Pulsa **Añadir → Añadir columna** para elegir un nombre, una posición y un valor inicial opcional. Se aplica a todas las filas, incluso las que quedan fuera del filtro. El menú de la cabecera permite insertar a la izquierda o a la derecha y eliminar la columna.
- Para borrar un valor, selecciona su celda y pulsa **Supr** o **Retroceso**. También puedes usar **Vaciar celda** con el botón derecho. Al pegar una fila con tabuladores desde una hoja de cálculo se rellenan las columnas visibles desde la celda seleccionada. El formulario de fila permite pegar también en campos ocultos.
- Antes de borrar una fila o columna, Folio pide confirmación. **Deshacer** y **Rehacer** incluyen los cambios de estructura y tratan la edición conjunta de varios campos como una sola operación.

![Formulario para insertar una fila](docs/insertar-fila.png)

Los cambios quedan en memoria hasta que uses **Guardar como**. Una copia completa respeta las inserciones y eliminaciones en el orden del documento. Exportar la vista conserva los resultados en el orden mostrado. Ambas opciones incluyen las columnas ocultas y conservan el CSV de origen. Si el archivo carece de cabecera, los nombres de las columnas nuevas solo aparecen en la interfaz.

Las condiciones y el orden se adaptan cuando se desplazan las columnas. La vista vuelve a todas las filas si quitas una columna usada para filtrar u ordenar, o si cambias la estructura de columnas durante una búsqueda global.

## Cómo combinar filtros

![Editor de filtros con dos grupos](docs/filtros.png)

Para encontrar los pedidos de Madrid o Vigo con importe entre 500 y 1200 que sigan pendientes o en tránsito, elige **Todos los grupos (Y)**.

- En el primer grupo selecciona **Todas las condiciones (Y)**. Usa `Ciudad → es uno de → Madrid|Vigo` e `Importe → está entre → 500 y 1200`.
- En el segundo grupo selecciona **Alguna condición (O)**. Usa `Estado → es igual a → Pendiente` y `Estado → es igual a → En tránsito`.

Los rangos incluyen ambos límites. Los operadores de comparación interpretan números decimales con punto o coma, sin separadores de miles, y fechas en formato ISO (`2026-04-15`) o `DD/MM/AAAA` (`15/04/2026`). Las fechas con hora admiten segundos y zona. La igualdad compara el texto literal. También hay operadores de prefijo, sufijo, vacío, exclusión y expresiones regulares de Rust. En las listas (`es uno de` / `no es uno de`), **Elegir** sugiere hasta 100 valores a partir de las primeras 2048 filas; puedes separar valores con `|` (se recortan espacios alrededor del separador y `\|` representa un `|` literal).

### Tiempo de consulta

El cronómetro de la barra inferior avanza durante la consulta. Al terminar, muestra milisegundos o segundos junto al recuento de filas. **Filtro** incluye tanto las búsquedas como las condiciones avanzadas. **Filtro y orden** mide ambas operaciones juntas. **Orden** indica que solo se ordenó la tabla.

El intervalo empieza cuando la interfaz lanza la consulta y termina cuando recibe el resultado de Rust. Quedan fuera la espera al teclear, la validación del formulario y el dibujo posterior de las filas. Cada archivo abierto conserva su última medición válida. Cancelar una consulta mantiene la anterior. Al volver a **Todas las filas** desaparece el cronómetro.

Junto al tiempo aparece el método usado. Al situar el cursor sobre el cronómetro verás el número de filas evaluadas y los hilos empleados, o una indicación de que el resultado estaba en caché.

- **Paralelo** reparte la consulta entre un máximo de 12 hilos según el equipo y las filas disponibles. Los bloques empiezan en registros completos, incluso con saltos de línea entre comillas. **Secuencial** indica que bastó un solo hilo.
- **Incremental** parte de un resultado anterior que contiene todas las posibles coincidencias. Por ejemplo, al añadir una condición con **Y**, Folio evalúa las filas que ya cumplían las anteriores. Al ampliar una condición con **O** puede ser necesario recorrer el archivo entero.
- **Caché** recupera un resultado con los mismos criterios y la misma ordenación. Editar, deshacer o rehacer vacía la caché del archivo. Para medir de nuevo la consulta completa, cierra el archivo y vuelve a abrirlo.

![Consulta en paralelo sobre los pedidos de 5 GB](docs/tiempo-filtro.png)

### Atajos

| Acción | Mac | Windows |
| --- | --- | --- |
| Abrir | ⌘ O | Ctrl O |
| Abrir con vista previa | ⌘ Mayús O | Ctrl Mayús O |
| Buscar | ⌘ F | Ctrl F |
| Buscar y reemplazar | ⌘ H | Ctrl H |
| Filtros | ⌘ Mayús F | Ctrl Mayús F |
| Ir a una fila | ⌘ G | Ctrl G |
| Deshacer | ⌘ Z | Ctrl Z |
| Rehacer | ⌘ Mayús Z | Ctrl Mayús Z |
| Guardar copia | ⌘ S | Ctrl S |

## Rendimiento y límites

El motor procesa las primeras 256 filas y continúa leyendo en segundo plano. Para archivos grandes distribuye bloques de hasta 2 MiB entre un máximo de 10 hilos. Respeta las comillas y los saltos de línea de cada registro. Si encuentra un registro mayor de 2 MiB o una comilla anómala, procesa ese tramo con el lector secuencial y reanuda la indexación en paralelo en los bloques siguientes. Guarda un desplazamiento de 64 bits cada 64 registros. La cuadrícula virtualiza filas y columnas y recorta la previsualización de cada campo a 4096 bytes. Al editar se recupera el valor completo. El filtro y la ordenación trabajan sobre el archivo entero cuando termina la lectura inicial.

El índice básico ocupa aproximadamente 0,125 bytes por fila, además del espacio reservado por los vectores. La lectura en paralelo también guarda un byte por registro para las primeras 67.108.864 filas, con un máximo de 64 MiB por archivo. Ese byte permite saltarse el resto de la fila una vez leídas las columnas que requiere el filtro. En el CSV de 5 GB se usan unos 33 MiB de datos adicionales para estas longitudes, más la capacidad reservada por el vector.

En archivos UTF-8 con separadores literales (de un byte o varios caracteres, sin agrupación de espacios), el filtro puede comparar las primeras 16 columnas de origen directamente en el búfer de lectura, sin copiar cada registro. Este camino se usa sin búsqueda global ni ordenación. Las reglas dejan de leer columnas en cuanto se conoce el resultado lógico. La indexación en paralelo de separadores multicaracter y espacios agrupados utiliza un analizador directo en memoria sin copiar campos. Cuando hay espacios agrupados, campos entrecomillados en las columnas necesarias, registros de más de 255 bytes o ediciones de celdas, el motor usa el lector completo en los bloques afectados.

Las inserciones y eliminaciones se representan mediante tramos de filas de origen y referencias estables a las columnas. Un valor inicial común se guarda una sola vez. Así se puede añadir una columna a millones de filas sin reescribir todo el archivo. Las operaciones de deshacer guardan los cambios individuales.

Una vista filtrada u ordenada conserva un identificador de 8 bytes por resultado. Las claves de ordenación se dividen en bloques con un objetivo de 64 MiB antes de mezclarse mediante archivos temporales. Las ediciones recalculan la pertenencia y la posición de la fila afectada. La memoria real también depende del tamaño de cada registro, las ediciones, las vistas activas y el motor de la interfaz. Ordenar archivos grandes y guardar copias requiere espacio de disco libre.

Por archivo abierto se conservan hasta ocho consultas recientes con un límite conjunto de 96 MiB para sus vectores de identificadores y posiciones. Hasta 48 MiB por resultado se pueden destinar a posiciones de lectura directa. Si un resultado supera el límite de caché, la vista actual puede seguir usándolo mientras esté activa. El motor compara el tamaño y la fecha de modificación del archivo antes y después de consultar y avisa si detecta un cambio externo.

### Prueba con Pedidos-5GB.csv

El archivo de prueba tiene 4.999.999.875 bytes, 17 columnas y 34.379.765 registros. Folio detecta punto y coma y UTF-8. El filtro combina `Ciudad = Madrid`, `Estado = En tránsito` e `Importe ≥ 500` mediante **Y**.

Para medir el efecto de los nuevos separadores se alternaron los motores de Folio 0.2.0 y 0.3.0 en un Mac con M1 Max de 10 núcleos. Cada ejecución arrancó un proceso nuevo en modo release y abrió el mismo archivo. Las medianas de nueve ejecuciones por versión fueron las siguientes.

| Operación del motor | Folio 0.2.0 | Folio 0.3.0 |
| --- | ---: | ---: |
| Apertura e indexación | 1,778 s | 1,681 s |
| Filtro completo sin caché | 519 ms | 486 ms |
| Añadir `Canal = Web` con **Y** | 80 ms | 74 ms |

Se compararon los números de pedido, las posiciones y el orden de los resultados en ambas versiones. Coincidieron los 152.897 pedidos del filtro completo y los 35.738 de la consulta incremental.

La prueba de interfaz en Chromium con el motor de Folio 0.3.0 mide el tiempo que muestra la barra inferior. También verifica que la vista previa detecta las 17 columnas, que cancelar conserva el filtro actual y que se mantiene la caché.

| Operación | Filas evaluadas | Coincidencias | Prueba 1 | Prueba 2 | Prueba 3 | Mediana |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Filtro completo en paralelo | 34.379.765 | 152.897 | 495 ms | 482 ms | 472 ms | 482 ms |
| Repetición desde caché | 0 | 152.897 | 2 ms | 2 ms | 2 ms | 2 ms |
| Añadir `Canal = Web` con **Y** | 152.897 | 35.738 | 83 ms | 79 ms | 91 ms | 83 ms |
| Recalcular las cuatro reglas tras insertar una columna y una fila coincidente | 34.379.766 | 35.739 | 539 ms | 482 ms | 500 ms | 500 ms |

En la aplicación instalada en macOS, la primera ejecución de la vista «Madrid · En tránsito · ≥ 500» marcó **503 ms**. La vista previa detectó las 17 columnas y mostró seis registros.

La primera consulta se mide al terminar el índice, con la caché de resultados vacía. El sistema operativo puede conservar datos del archivo en memoria. Los tiempos dependen del equipo, de la carga del sistema, de la selectividad y de los operadores. En una sesión anterior, la interfaz de Folio 0.2.0 había marcado 437 ms de mediana para el filtro completo. La comparación alternada de los motores usa las mismas condiciones de prueba para ambas versiones.

#### Comparativa con separador doble (`||`) en 5 GB (Folio 0.3.1)

Con los mismos 34.379.765 pedidos convertidos al separador `||` (5.550.076.131 bytes, +11 % de tamaño al añadir un segundo carácter en cada separación), la proyección multicaracter y el indexador directo en memoria igualan el rendimiento proporcional al tamaño del archivo (medianas de 6 pasadas alternas en el mismo M1 Max, con resultados idénticos):

| Operación del motor | `;` (5,00 GB) | `\|\|` (5,55 GB, 0.3.0) | `\|\|` (5,55 GB, 0.3.1) | Ratio final `\|\|` / `;` |
| --- | ---: | ---: | ---: | ---: |
| Apertura e indexación | 1,73 s | 3,05 s | **1,59 s** | 0,92× |
| Filtro completo sin caché | 438 ms | 2,83 s | **480 ms** | 1,10× |
| Añadir `Canal = Web` con **Y** | 79 ms | 93 ms | **90 ms** | 1,14× |
| Repetición desde caché | 0,06 ms | 0,07 ms | **0,07 ms** | 1,17× |

[Ver la consulta incremental en la barra inferior](docs/tiempo-incremental.png)

## Desarrollo

Se necesita Rust estable, Node.js y las herramientas nativas de Tauri para la plataforma. Si Rust se instaló en la cuenta con rustup y la terminal aún no encuentra Cargo, ejecuta `source "$HOME/.cargo/env"` en macOS.

```sh
npm ci
npm run desktop
```

El comando de escritorio inicia Vite y la ventana Tauri. La aplicación usa los comandos del motor nativo. Vite por sí solo sirve únicamente los recursos web.

```sh
npm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo test --locked --release --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --release --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
npx playwright install chromium
npm test
cargo run --release --manifest-path src-tauri/Cargo.toml --example benchmark -- 50000000
cargo run --release --manifest-path src-tauri/Cargo.toml --example benchmark -- 2000000 sort
```

Las pruebas de interfaz usan Chromium y un proceso Rust real comunicado por la entrada y salida estándar. El ejemplo de rendimiento genera el archivo en la carpeta temporal y lo elimina al finalizar.

### Reproducir la prueba de 5 GB

El archivo de datos se genera localmente con una semilla fija. Los pedidos y los nombres son ficticios. Desde la raíz del proyecto en macOS, con al menos 5 GB libres, puedes crearlo una sola vez con estos comandos.

```sh
mkdir -p .build
rustc --edition 2021 -O scripts/generar_pedidos.rs -o .build/generar_pedidos
.build/generar_pedidos
```

Si ya tienes `datos-prueba/Pedidos-5GB.csv`, pasa directamente a la prueba. El filtro de Madrid, estado «En tránsito» e importe mayor o igual a 500 debe devolver 152.897 filas. El siguiente comando repite la medición tres veces, con una única ejecución simultánea.

```sh
FOLIO_5GB="$PWD/datos-prueba/Pedidos-5GB.csv" npm test -- --repeat-each=3 --workers=1 -g 'tiempo del filtro de referencia'
```

### Crear los paquetes

Para generar los paquetes desde macOS, instala con rustup los objetivos `aarch64-apple-darwin`, `x86_64-apple-darwin` y `x86_64-pc-windows-gnullvm`. Ejecuta `scripts/release-mac.sh` para el paquete universal. Para Windows usa `scripts/release-windows.sh` con `LLVM_MINGW` apuntando a la raíz del toolchain LLVM-MinGW. El script también busca la instalación local en `.build/mingw`.
