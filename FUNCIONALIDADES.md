# Funcionalidades implementadas — Folio CSV 2.0.0

## 1. Motor de lectura, formatos y codificaciones

- Apertura e indexación paralela en Rust de archivos delimitados grandes, probada con un CSV de 5 GB y 34.379.765 filas sin cargarlo entero en memoria.
- Detección automática de coma, punto y coma, tabulador, barra vertical, dos puntos, almohadilla, virgulilla, espacio simple, uno o más espacios y separadores dobles (`||` y `::`). Se pueden elegir manualmente esos separadores u otros literales, como «<|>», «%%» o «§».
- Soporte de codificaciones UTF-8, Windows-1252, UTF-16LE y UTF-16BE (en streaming).
- Vista previa de archivos de texto antes de abrir o al releer. Examina hasta 128 KiB y avisa si detecta una sola columna, filas desiguales o registros truncados. Excel lee la hoja seleccionada completa.
- **JSON** y **JSON Lines** (.jsonl y .ndjson) con aplanado opcional de objetos anidados hasta 3 niveles. En la vista previa se puede elegir entre las filas de una respuesta de API y el objeto completo, incluidos sus campos y listas. Si una clave literal con puntos coincide con una ruta anidada, se escapa el punto literal para conservar ambas.
- Lectura directa de archivos comprimidos **Gzip** (`.csv.gz`, `.tsv.gz`, `.json.gz`, `.jsonl.gz`), incluido gzip multi-miembro.
- Lectura de libros **Excel** (.xlsx, .xlsm, .xlsb, .xls y .ods) con selector de hoja, detección de la primera hoja con datos y soporte de fechas.
- Lectura de **Apache Parquet** (`.parquet`) con compresión Snappy, Brotli, Gzip y LZ4. Los archivos con compresión Zstd muestran un aviso explícito.

## 2. Exploración, filtrado y ordenación

- Búsqueda global con opción de distinguir mayúsculas, combinable con filtros avanzados.
- Editor de filtros con grupos combinables por Y / O, operadores de texto, rangos numéricos (con punto o coma), fechas ISO y `DD/MM/AAAA`, listas con sugerencias (`es uno de` / `no es uno de`), vacíos y expresiones regulares.
- Cronómetro de consulta con indicador de método (paralelo, secuencial, incremental o caché) y cancelación de consultas en curso.
- Ordenación por una o **varias columnas** (``Mayús + clic`` en cabecera o diálogo **Ordenar**), con ordenación externa en disco para tablas grandes.
- Fijar columnas a la izquierda, reordenar columnas (arrastrando o desde menú), ocultar/mostrar columnas y ajustar altura de filas.
- Selección de rangos con `Mayús + clic`, arrastre o `Mayús + flechas`. La barra inferior indica recuento, suma y media, y avisa cuando el cálculo es parcial. La copia TSV incluye las celdas fuera de pantalla y conserva tabuladores, comillas y saltos de línea.
- Vistas guardadas por archivo (guardan búsqueda, filtros y orden en el equipo).

## 3. Edición, análisis y limpieza de datos

- Edición de celdas en línea y edición completa de fila, con pegado en múltiples columnas y borrado rápido.
- Inserción y eliminación de filas y columnas con confirmación y adaptación automática de filtros y orden.
- **Buscar y reemplazar** (`⌘ H` o `Ctrl H`) literal o con expresiones regulares, vista previa y un único Deshacer. Tanto el reemplazo como las transformaciones admiten hasta 200.000 celdas modificadas en cada operación.
- **Estadísticas rápidas de columna** en paralelo con recuento de celdas rellenas y vacías, hasta 100.000 valores únicos, suma, media, mínimo, máximo y valores más frecuentes con clic para filtrar.
- **Agrupar por** en paralelo con recuento, suma, promedio, mínimo y máximo. El clic filtra por el valor exacto del grupo. Se muestran hasta 500 grupos en pantalla y se pueden copiar en TSV hasta 50.000. Si se alcanza el límite, se avisa y los grupos retenidos incluyen todas sus filas.
- **Buscar y limpiar duplicados** por una o varias columnas. La vista temporal respeta el orden y se cierra al quitar «Solo duplicados», cambiar la consulta o editar los datos. La eliminación conserva la primera aparición del ámbito elegido y se deshace en un paso. Los límites son 500.000 claves y 200.000 filas eliminadas por operación.
- **Transformaciones rápidas de columna** (recortar espacios, normalizar espacios internos, MAYÚSCULAS, minúsculas, Tipo Título, decimal coma a punto y punto a coma) con vista previa y Deshacer atómico.
- **Comparar con otro archivo** trabaja sin conexión sobre los dos documentos completos, incluidas las ediciones pendientes. Admite emparejamiento por posición o por clave (simple o compuesta), respeta la opción de mayúsculas y empareja claves y cabeceras repetidas por orden de aparición.
  - **Rápido** muestra hasta 500 diferencias y acepta hasta 200.000 filas en el primer archivo cuando se empareja por clave.
  - **En disco** permite comparar sin un tope fijo de filas ni de diferencias. Se selecciona por defecto si algún documento supera 200.000 filas. Admite cancelación, filtrado sobre todo el informe, páginas de 100 diferencias con salto directo, exportación completa o filtrada a TSV y plan de conciliación completo en JSONL (`A → B`). Requiere espacio libre para los archivos temporales, que se eliminan al cerrar el informe.
  - **Opciones avanzadas y comparación visual**: mapeo y exclusión manual de columnas (con aviso explícito de `Excluidas`), normalización de espacios/acentos/fechas/decimales, tolerancias absoluta y porcentual, perfiles guardados en el equipo, resaltado inline de cambios dentro de cada celda modificada, vista de fila completa y salto directo a la fila en A o B.
- **Combinar (JOIN)** permite cruzar dos archivos abiertos en modo `INNER`, `LEFT`, `RIGHT`, `FULL` y `Anti-JOIN` por clave simple o compuesta, con selección de columnas de B, sufijo automático, recorte y mayúsculas opcionales, vista previa, cancelación y exportación atómica en CSV o TSV. Usa hash en memoria hasta 100.000 filas en B (`INNER`/`LEFT`/`Anti-JOIN`) y ordenación externa en disco para el resto (límite de 50.000 filas repetidas por clave en B).
- **Unir archivos** apila verticalmente 2 o más archivos abiertos por **Unión**, **Intersección** (con lista explícita de columnas omitidas) o **Por posición**, con columna opcional de archivo origen, deduplicación exacta (hasta 500.000 claves únicas) y soporte de vista filtrada.
- **Dividir archivo** genera archivos CSV o TSV **por número de filas**, **en N partes iguales** (hasta 1.000 archivos) o **por valor de columna** (hasta 500 valores distintos, máximo 64 descriptores abiertos), con sanitización segura en una sola pasada, desambiguación insensible a mayúsculas y escritura transaccional que rechaza enlaces simbólicos y sobrescrituras no autorizadas.
- **Auditoría y calidad de datos** perfila cada columna (tipo inferido, posibles claves únicas, vacíos, únicos acotados, espacios extremos, caracteres de control/invisibles, tipos mixtos, mayúsculas inconsistentes y atípicos numéricos mediante Welford) con índice de salud 0–100, ejemplos clicables con salto a fila y exportación atómica CSV/TSV/JSON. Incluye un motor de **reglas de validación** (`no vacío`, `único` hasta 500.000 claves, `tipo`, `rango`, `longitud`, `regex` y `valores permitidos` en una sola pasada) con perfiles locales, vista previa de 500 incidencias y exportación completa sin tope.
- **Fórmulas y transformaciones avanzadas** incluye un parser propio con referencias `[Columna]`, operadores, `IF` perezoso, `IFERROR`, funciones matemáticas, de texto, lógicas, fechas y `REGEX_EXTRACT` (profundidad máxima 64, errores explícitos `#ERROR`). Añade **dividir columna** (literal o regex hasta 20 partes conservando el resto), **combinar columnas**, **rellenar huecos** (hacia abajo, arriba o valor fijo) y **extraer regex** en una nueva columna, todo con vista previa y **Deshacer atómico en un solo paso** (límite de 200.000 celdas).
- **Automatización y recetas** permite encadenar hasta 50 pasos portables en JSON (máx. 1 MiB) o en biblioteca local con 11 operaciones (transformar, reemplazar, deduplicar, fórmula, dividir, combinar, rellenar, extraer regex, filtrar, añadir/eliminar columna), validación previa de esquema, rollback atómico ante fallo, **Deshacer en un único paso** y ejecución por lotes de hasta 200 archivos con protección contra colisiones y enlaces simbólicos.
- **Tablas dinámicas y gráficos** ofrece tablas dinámicas 1D/2D con promedio ponderado exacto (`recuento`, `no vacíos`, `suma`, `promedio`, `mínimo`, `máximo`), agrupación explícita de excedentes en «Otros», drill-down con clic, copia TSV y exportación atómica CSV/TSV. Incluye gráficos SVG nativos (**barras**, **líneas**, **sectores**, **histograma** y **dispersión** con correlación `r` de Pearson) y exportación SVG validada.
- **Motor SQL integrado** de solo lectura sobre una o varias pestañas abiertas (`SELECT [DISTINCT]`, `INNER`/`LEFT`/`RIGHT`/`FULL JOIN` con hash join automático, `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY`, `LIMIT`/`OFFSET`, `CASE WHEN`, `LIKE`/`ILIKE` iterativo `O(n·m)`, agregados y funciones escalares). Rechaza escritura/DDL, múltiples sentencias y anidamiento > 64; muestra hasta 5.000 filas con aviso explícito, incluye historial local y exporta el 100% de forma atómica en CSV, TSV, JSON o JSON Lines.
- **CLI `folio-cli`** sin dependencias extra con subcomandos `info`, `sql`, `diff`, `audit`, `recipe`, `convert` y `split`, salida estructurada `--json` y validación segura de destinos (rechaza enlaces simbólicos y sobrescritura de archivos de entrada).
- Historial completo de **Deshacer y Rehacer** (incluye ediciones, reemplazos, transformaciones, eliminaciones masivas y cambios de estructura) sin modificar nunca el archivo original.

## 4. Exportación, portapapeles y utilidades de escritorio

- **Guardar como** permite exportar el archivo completo o la vista filtrada y ordenada, con todas las columnas o solo las visibles, en los siguientes formatos.
  - **CSV / TSV** en UTF-8 con BOM opcional. CSV conserva el separador de origen y TSV fuerza tabuladores.
  - **Excel (.xlsx)** con cabecera en negrita si la hay y números tipados. Conserva como texto los códigos con ceros iniciales y los números de más de 15 dígitos significativos. Conserva las filas vacías al final y rechaza exportaciones de más de 1.048.576 filas incluida la cabecera o 16.384 columnas.
  - **JSON y JSON Lines** con conversión de números, booleanos, celdas vacías a null, objetos y listas. Los nombres repetidos reciben sufijos únicos que respetan los nombres existentes.
- Copia de fila o selección como **JSON**, **Markdown** o `SQL INSERT` desde el menú de fila. JSON y SQL conservan los enteros fuera del rango seguro como texto. La copia de rangos admite hasta 5.000 celdas y la recuperación de valores completos desde el motor tiene un límite de 32 MiB. Si se supera un límite, se avisa sin copiar datos parciales.
- **Archivos recientes** con hasta 10 entradas en la barra lateral y 5 en la pantalla de inicio. La barra lateral permite borrar una entrada o vaciar la lista.
- **8 temas visuales** (Claro, Papel, Glaciar, Alto contraste, Oscuro, Noche nórdica, Grafito cálido y Medianoche, más automático del sistema) y atajos de teclado.
- Aplicación de escritorio local para **macOS** (universal Intel y Apple Silicon) y **Windows x64** portable. La suite habitual incluye 154 pruebas, 106 de Rust y 48 de Playwright. La prueba adicional de 5 GB se activa con `FOLIO_5GB`. El repositorio incluye flujos de integración y publicación en GitHub Actions.
