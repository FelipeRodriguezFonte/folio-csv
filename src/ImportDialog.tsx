import { useEffect, useState } from 'react'
import { AlertTriangle, FileSpreadsheet, LoaderCircle, Table2 } from 'lucide-react'
import { Dialog } from './controls'
import { formats, isJsonFormat, n, request, separatorLabel, type Format } from './model'

type Preview = {
  format: Format
  columns: string[]
  rows: string[][]
  width: number
  uneven: boolean
  incomplete: boolean
  detection?: { confidence: 'low' | 'medium' | 'high'; alternative: string | null; records: number } | null
  sheets?: string[]
}

export function ImportDialog({
  path,
  format,
  opening = false,
  apply,
  close,
}: {
  path: string | null
  format: Format
  opening?: boolean
  apply: (f: Format) => void
  close: () => void
}) {
  const [f, set] = useState(format)
  const [custom, setCustom] = useState(format.separator !== null && !Object.hasOwn(formats, format.separator))
  const [literal, setLiteral] = useState(custom ? format.separator! : '')
  const [result, setResult] = useState<{ forFormat: Format; preview?: Preview; error?: string }>()
  const preview = result?.forFormat === f ? result.preview : undefined
  const lastRows = result?.preview?.rows.length ?? 6
  const error = result?.forFormat === f ? result.error : undefined
  const name = path?.split(/[\\/]/).at(-1) ?? 'Pedidos.csv'
  const kind = preview?.format.kind ?? result?.preview?.format.kind ?? f.kind
  const isJson = isJsonFormat(preview?.format ?? result?.preview?.format ?? f)
  const isExcel = kind === 'xlsx'
  const isParquet = kind === 'parquet'
  const sheets = preview?.sheets ?? result?.preview?.sheets ?? []
  const emptySheet = isExcel && preview?.width === 0
  const invalid = !isJson && !isExcel && !isParquet && custom && !literal
  const value = custom ? 'custom' : f.collapseSpaces ? 'spaces' : (f.separator ?? '')
  useEffect(() => {
    if (invalid) return
    let stale = false
    const timer = setTimeout(
      () => {
        request<Preview>('preview', { path, format: f })
          .then((preview) => {
            if (!stale) setResult({ forFormat: f, preview })
          })
          .catch((e) => {
            if (!stale) setResult({ forFormat: f, error: String(e) })
          })
      },
      custom ? 170 : 0,
    )
    return () => {
      clearTimeout(timer)
      stale = true
    }
  }, [path, f, custom, invalid])
  function choose(v: string) {
    setCustom(v === 'custom')
    set({
      ...f,
      separator: v === 'custom' ? literal : v === 'spaces' ? ' ' : v || null,
      collapseSpaces: v === 'spaces',
    })
  }
  return (
    <Dialog
      wide
      title={opening ? 'Abrir con vista previa' : 'Opciones de lectura'}
      icon={<FileSpreadsheet />}
      close={close}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault()
          if (!preview || invalid || emptySheet) return
          apply(preview.format)
          close()
        }}
      >
        <div className="modalcontent formstack importsettings">
          {isExcel ? (
            <>
              <div className="readoptions">
                <label>
                  Hoja
                  <select
                    data-initial
                    aria-label="Hoja"
                    value={f.sheet ?? preview?.format.sheet ?? sheets[0] ?? ''}
                    onChange={(e) => set({ ...f, kind: 'xlsx', sheet: e.target.value })}
                  >
                    {sheets.map((s) => (
                      <option key={s} value={s}>
                        {s}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
              <label className="check">
                <input
                  type="checkbox"
                  checked={!f.noHeader}
                  onChange={(e) => set({ ...f, kind: 'xlsx', noHeader: !e.target.checked })}
                />
                Usar la primera fila como cabecera
              </label>
            </>
          ) : isParquet ? (
            <div className="hint">Formato Apache Parquet (columnas tipadas).</div>
          ) : (
            <>
              <div className={'readoptions' + (!isJson && custom ? ' custom' : '')}>
                {isJson ? (
                  <label>
                    Formato
                    <select
                      data-initial
                      aria-label="Formato"
                      value={(preview?.format.kind ?? f.kind) || 'json'}
                      onChange={(e) =>
                        set({
                          ...f,
                          kind: e.target.value as 'json' | 'json_root' | 'jsonl',
                          flatten: f.flatten ?? true,
                        })
                      }
                    >
                      <option value="json">JSON (array o respuesta de API)</option>
                      <option value="json_root">JSON (objeto completo)</option>
                      <option value="jsonl">JSON Lines (.jsonl)</option>
                    </select>
                  </label>
                ) : (
                  <>
                    <label>
                      Separador
                      <select
                        data-initial
                        aria-label="Separador"
                        value={value}
                        onChange={(e) => choose(e.target.value)}
                      >
                        <option value="">Detectar automáticamente</option>
                        {Object.keys(formats).map((v) => (
                          <option key={v} value={v}>
                            {separatorLabel({ ...f, separator: v, collapseSpaces: false })}
                          </option>
                        ))}
                        <option value="spaces">Uno o más espacios</option>
                        <option value="custom">Personalizado…</option>
                      </select>
                    </label>
                    {custom && (
                      <label>
                        Separador personalizado
                        <input
                          autoFocus
                          value={literal}
                          placeholder="Ej. &lt;|&gt; o %%"
                          spellCheck={false}
                          onChange={(e) => {
                            setLiteral(e.target.value)
                            set({ ...f, separator: e.target.value })
                          }}
                        />
                      </label>
                    )}
                  </>
                )}
                <label>
                  Codificación
                  <select
                    value={f.encoding ?? ''}
                    onChange={(e) => set({ ...f, encoding: e.target.value || null })}
                  >
                    <option value="">Detectar automáticamente</option>
                    <option>UTF-8</option>
                    <option>Windows-1252</option>
                    <option>UTF-16LE</option>
                    <option>UTF-16BE</option>
                  </select>
                </label>
              </div>
              {isJson ? (
                <div className="readoptions">
                  <label>
                    Profundidad del JSON
                    <select
                      value={f.jsonDepth ?? (f.flatten === false ? 1 : 3)}
                      onChange={(e) => {
                        const depth = Number(e.target.value)
                        set({ ...f, kind, jsonDepth: depth, flatten: depth > 1 })
                      }}
                    >
                      <option value={1}>1 nivel</option>
                      {[2, 3, 4, 5, 6, 7, 8].map((depth) => (
                        <option key={depth} value={depth}>
                          {depth} niveles{depth === 3 ? ' (predeterminado)' : ''}
                        </option>
                      ))}
                    </select>
                  </label>
                  <div className="hint">Las listas y los objetos más profundos se conservan en una celda.</div>
                </div>
              ) : (
                <label className="check">
                  <input
                    type="checkbox"
                    checked={!f.noHeader}
                    onChange={(e) => set({ ...f, noHeader: !e.target.checked })}
                  />
                  Usar la primera fila como cabecera
                </label>
              )}
            </>
          )}
          <section
            className="previewarea"
            aria-label="Vista previa del archivo"
            aria-busy={!invalid && !error && !preview}
          >
            <div className="previewtitle">
              <Table2 />
              <b>Vista previa</b>
              <span className="ellipsis" title={name}>
                {name}
              </span>
              {preview && (
                <span className="widthtag">
                  {n(preview.width)} {preview.width === 1 ? 'columna' : 'columnas'}
                </span>
              )}
            </div>
            {preview ? (
              <>
                <div className="previewscroll" tabIndex={0}>
                  {preview.columns.length > 0 && (
                    <table aria-label="Vista previa">
                      <thead>
                        <tr>
                          <th scope="col">#</th>
                          {preview.columns.map((c, i) => (
                            <th scope="col" key={i} title={c}>
                              {c}
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {preview.rows.map((row, i) => (
                          <tr key={i}>
                            <th scope="row">{i + 1}</th>
                            {preview.columns.map((_, j) => (
                              <td key={j} title={row[j]}>
                                {row[j] ?? ''}
                              </td>
                            ))}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                  {!preview.rows.length && (
                    <div className="previewmessage">
                      {preview.incomplete
                        ? 'La primera fila supera el tamaño de la muestra.'
                        : 'Sin filas de datos en la muestra.'}
                    </div>
                  )}
                </div>
                <div className="previewsummary" role="status">
                  <span className="ellipsis" title={separatorLabel(preview.format)}>
                    {!(isJson ? f.kind : f.separator) && 'Detectado · '}
                    {separatorLabel(preview.format)}
                  </span>
                  <span>{preview.format.encoding}</span>
                  <span>
                    {preview.width > preview.columns.length
                      ? 'Primeras ' + preview.columns.length + ' columnas'
                      : 'Muestra de ' +
                        preview.rows.length +
                        (preview.rows.length === 1 ? ' fila' : ' filas')}
                  </span>
                </div>
              </>
            ) : (
              <div
                className="previewmessage"
                style={{
                  minHeight: 'min(' + (73 + 34 * lastRows) + 'px, clamp(158px, calc(30vh + 38px), 287px))',
                }}
                role={error ? 'alert' : 'status'}
              >
                {invalid ? (
                  'Escribe uno o varios caracteres para ver el resultado.'
                ) : error ? (
                  <>
                    <AlertTriangle />
                    {error}
                  </>
                ) : (
                  <>
                    <LoaderCircle className="spin" />
                    Leyendo la muestra…
                  </>
                )}
              </div>
            )}
          </section>
          {preview?.detection && (
            <p className={preview.detection.confidence === 'low' ? 'readwarning' : 'hint'} role="status">
              Confianza {{ low: 'baja', medium: 'media', high: 'alta' }[preview.detection.confidence]}
              {preview.detection.records > 0 &&
                ' · ' +
                  preview.detection.records +
                  (preview.detection.records === 1 ? ' registro analizado' : ' registros analizados')}
              {preview.detection.alternative &&
                ' · También encaja ' +
                  separatorLabel({ ...f, separator: preview.detection.alternative, collapseSpaces: false }) +
                  '. Comprueba las columnas antes de abrir.'}
            </p>
          )}
          {preview &&
            [
              emptySheet && 'Esta hoja está vacía. Selecciona otra hoja para abrir el libro.',
              preview.width === 1 &&
                'Solo se ha encontrado una columna. Prueba otro separador si esperabas varias.',
              preview.uneven &&
                'Hay filas con distinto número de campos. Comprueba el separador y las comillas.',
              preview.incomplete &&
                'La muestra de 128 KiB termina en un registro incompleto. Puedes abrir el archivo para leerlo entero.',
            ]
              .filter((msg): msg is string => Boolean(msg))
              .map((msg) => (
                <div className="readwarning" key={msg}>
                  <AlertTriangle />
                  {msg}
                </div>
              ))}
          {!opening && (
            <p className="hint">
              La vista previa usa el archivo original. Al volver a leer se restablecen los filtros y el orden.
            </p>
          )}
        </div>
        <footer>
          <button type="button" className="btn" onClick={close}>
            Cancelar
          </button>
          <button type="submit" className="btn primary" disabled={!preview || invalid || emptySheet}>
            {opening ? 'Abrir archivo' : 'Volver a leer'}
          </button>
        </footer>
      </form>
    </Dialog>
  )
}
