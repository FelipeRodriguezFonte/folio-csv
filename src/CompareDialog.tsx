import { automatic, asRules, ComparisonOptions, ComparedRow, type Settings } from './ComparisonOptions'
import { useEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, ChevronLeft, ChevronRight, FolderOpen, GitCompareArrows } from 'lucide-react'
import { Dialog } from './controls'
import { type DiffResult, type DiffRow, type Doc, type Status, n, request, tsvLine } from './model'

type Filter = 'all' | DiffRow['kind']
type DiskPage = { report: number; pageSize: number; rows: DiffRow[] }
type Activity = 'pick' | 'compare' | 'export' | 'patch' | 'page' | null
const labels = { added: 'Añadida', removed: 'Eliminada', modified: 'Modificada' }
const filters = [
  ['all', 'Todas'],
  ['modified', 'Modificadas'],
  ['added', 'Añadidas'],
  ['removed', 'Eliminadas'],
] as const

function comparisonLabels(columns: Doc['info']['columns']) {
  const seen = new Set<string>()
  const repeated = new Set<string>()
  for (const { name } of columns) {
    if (seen.has(name)) repeated.add(name)
    seen.add(name)
  }
  const labels = columns.map(({ name }, i) =>
    repeated.has(name) ? `${name} (columna ${i + 1})` : name,
  )
  // Resolve collisions between literal headers (e.g. "Valor (columna 2)") and generated labels.
  for (;;) {
    const counts = new Map<string, number>()
    for (const label of labels) counts.set(label, (counts.get(label) ?? 0) + 1)
    const collisions = labels
      .map((label, i) => ({ label, i }))
      .filter(
        ({ label, i }) =>
          (counts.get(label) ?? 0) > 1 && label !== `${columns[i].name} (columna ${i + 1})`,
      )
    if (!collisions.length) break
    for (const { i } of collisions) labels[i] = `${labels[i]} (columna ${i + 1})`
  }
  for (;;) {
    const counts = new Map<string, number>()
    for (const label of labels) counts.set(label, (counts.get(label) ?? 0) + 1)
    const extra = labels
      .map((label, i) => ({ label, i }))
      .filter(({ label }) => (counts.get(label) ?? 0) > 1)
    if (!extra.length) break
    for (const { i } of extra) labels[i] = `${labels[i]} (columna ${i + 1})`
  }
  return labels
}

export function CompareDialog({
  doc,
  docs,
  onPickOther,
  onJump,
  close,
}: {
  doc: Doc
  docs: Doc[]
  onPickOther: () => Promise<Doc | undefined>
  onJump?: (docId: number, rowZeroBased: number) => void
  close: () => void
}) {
  const others = docs.filter((d) => d.id !== doc.id)
  const [otherId, setOtherId] = useState<number>(others[0]?.id ?? 0)
  const [settings, setSettings] = useState<Settings>(() => automatic(doc, others[0]))
  const { keys, mapping, caseSensitive } = settings
  const keyColumn = keys.length > 1 ? 'multiple' : keys.length === 1 ? String(keys[0]) : ''
  const panel = useRef<HTMLDetailsElement>(null)
  const [diskChoice, setDiskChoice] = useState<boolean>()
  const [filter, setFilter] = useState<Filter>('all')
  const [result, setResult] = useState<DiffResult | null>(null)
  const [keepKeys, setKeepKeys] = useState(false)
  const [archive, setArchive] = useState<DiskPage | null>(null)
  const [start, setStart] = useState(0)
  const [busy, setBusy] = useState<Activity>(null)
  const [work, setWork] = useState(0)
  const [canceling, setCanceling] = useState(false)
  const [copied, setCopied] = useState(false)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState('')
  const alive = useRef(true)
  const report = archive?.report
  const otherDoc = others.find((d) => d.id === otherId) ?? others[0]
  const [detected, setDetected] = useState<number | null>()
  const skipDetection = useRef<() => void>(() => {})
  const otherReady = otherDoc?.info.status.ready
  const otherError = otherDoc?.info.status.error
  const detecting = !!otherDoc && !otherError && detected === undefined
  const labelsA = useMemo(() => comparisonLabels(doc.info.columns), [doc.info.columns])
  const labelsB = useMemo(() => comparisonLabels(otherDoc?.info.columns ?? []), [otherDoc?.info.columns])
  useEffect(() => {
    setDetected(undefined)
    if (!otherReady || !otherDoc || otherError) return
    let pending = true
    const stop = () => {
      if (!pending) return
      pending = false
      void request('cancel', { id: doc.id }).catch(() => {})
    }
    skipDetection.current = () => {
      stop()
      setDetected(null)
    }
    request<number | null>('detect_diff_key', { id: doc.id, other: otherDoc.id })
      .then((index) => {
        if (!pending) return
        setDetected(index)
        if (index != null) setSettings((prev) => ({ ...prev, keys: [index] }))
      })
      .catch((e) => {
        if (!pending) return
        setDetected(null)
        setError('No se pudo detectar la clave. ' + String(e))
      })
      .finally(() => {
        pending = false
      })
    return () => {
      stop()
      skipDetection.current = () => {}
    }
  }, [doc.id, otherDoc?.id, otherReady, otherError])
  const paired = mapping.filter((i) => i >= 0).length
  const selectedFields = settings.fields && new Set(settings.fields)
  const fieldCount = mapping.filter(
    (j, i) => j >= 0 && !keys.includes(i) && (!selectedFields || selectedFields.has(i)),
  ).length
  const suggested = result?.suggestedKey
  const review = suggested != null && !keepKeys
  const keyNames = keys.map((i) => labelsA[i]).join(' + ')
  const aRows = doc.info.status.total
  const bRows = otherDoc?.info.status.total ?? 0
  const disk = diskChoice ?? Math.max(aRows, bRows) > 200_000
  const total = result ? result.added + result.removed + result.modified : 0
  const count = result && filter !== 'all' ? result[filter] : total
  const shown =
    archive?.rows ?? result?.samples.filter((row) => filter === 'all' || filter === row.kind) ?? []
  const pageSize = archive?.pageSize ?? 1
  const last = Math.max(0, Math.ceil(count / pageSize) - 1) * pageSize
  const running = busy === 'compare' || busy === 'export' || busy === 'patch'
  const steps =
    busy === 'export' ? count : busy === 'patch' ? total : (aRows + bRows) * (disk && keyColumn ? 2 : 1)

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])
  useEffect(() => {
    if (report === undefined) return
    return () => {
      void request('close_diff', { report }).catch(() => {})
    }
  }, [report])
  useEffect(() => {
    if (!running) return
    let stale = false
    let timer: number
    async function poll() {
      try {
        const status = await request<Status>('status', { id: doc.id })
        if (!stale) setWork(status.work)
      } catch {
        // The operation itself reports errors, including a closed document.
      }
      if (!stale) timer = window.setTimeout(poll, 450)
    }
    timer = window.setTimeout(poll, 450)
    return () => {
      stale = true
      window.clearTimeout(timer)
    }
  }, [running, doc.id])

  function reset() {
    setError('')
    setSaved('')
    setCopied(false)
    setResult(null)
    setKeepKeys(false)
    setArchive(null)
    setStart(0)
    setFilter('all')
  }

  function change(next: Settings) {
    setSettings(next)
    reset()
  }

  function selectOther(next: Doc) {
    if (next.id === doc.id) {
      setError('Ese es el archivo original. Elige otro archivo para comparar.')
      return
    }
    if (next.id !== otherDoc?.id) {
      setOtherId(next.id)
      setSettings(automatic(doc, next))
      setDiskChoice(undefined)
      reset()
    }
  }

  async function pickOther() {
    setBusy('pick')
    setError('')
    try {
      const next = await onPickOther()
      if (next) selectOther(next)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
    }
  }

  async function runDiff(next = settings) {
    if (!otherDoc || busy) return
    reset()
    setSettings(next)
    setBusy('compare')
    setWork(0)
    try {
      const params = {
        id: doc.id,
        other: otherDoc.id,
        options: { caseSensitive },
        rules: asRules(next),
        disk,
      }
      if (panel.current) panel.current.open = false
      if (disk) {
        const { summary, ...page } = await request<DiskPage & { summary: DiffResult }>('compare', params)
        if (!alive.current) {
          await request('close_diff', { report: page.report })
          return
        }
        setArchive(page)
        setResult(summary)
      } else {
        setResult(await request<DiffResult>('compare', params))
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function go(kind: Filter, offset: number) {
    if (busy) return
    setError('')
    setCopied(false)
    setSaved('')
    if (archive) {
      setBusy('page')
      try {
        const rows = await request<DiffRow[]>('diff_page', { report, filter: kind, start: offset })
        setArchive({ ...archive, rows })
      } catch (e) {
        setError(String(e))
        return
      } finally {
        setBusy(null)
      }
    }
    setFilter(kind)
    setStart(offset)
  }

  async function copyTsv() {
    const lines = [tsvLine(['Tipo', 'Clave', 'Columna', 'Antes', 'Después'])]
    for (const row of shown) {
      const prefix = [labels[row.kind], row.key]
      if (!row.changes.length) lines.push(tsvLine([...prefix, '', '', '']))
      for (const cell of row.changes) {
        lines.push(tsvLine([...prefix, cell.column, cell.before, cell.after]))
      }
    }
    try {
      await navigator.clipboard.writeText(lines.join('\n'))
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1800)
    } catch (e) {
      setError(String(e))
    }
  }

  async function saveReport(patch = false, csv = false) {
    if (!otherDoc || busy) return
    let temporary: number | undefined
    setSaved('')
    setError('')
    setWork(0)
    setBusy(patch ? 'patch' : 'export')
    try {
      if (!archive) {
        const full = await request<DiskPage>('compare', {
          id: doc.id,
          other: otherDoc.id,
          options: { caseSensitive },
          rules: asRules(settings),
          disk: true,
        })
        temporary = full.report
      }
      const path = await invoke<string | null>('export_diff', {
        report: report ?? temporary,
        csv,
        filter: patch ? 'all' : filter,
        patch,
      })
      if (path && patch) {
        setSaved('Plan de conciliación guardado en ' + path)
        return
      }
      if (path)
        setSaved(
          (count === 1 ? 'Se ha exportado 1 diferencia' : 'Se han exportado ' + n(count) + ' diferencias') +
            ' a ' +
            path,
        )
    } catch (e) {
      setError(String(e))
    } finally {
      if (temporary !== undefined) await request('close_diff', { report: temporary }).catch(() => {})
      setBusy(null)
      setCanceling(false)
    }
  }

  function cancelOrClose() {
    if (!busy) {
      close()
      return
    }
    if (!running || canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      setError(String(e))
      setCanceling(false)
    })
  }

  return (
    <Dialog wide title="Comparar archivos" icon={<GitCompareArrows />} close={cancelOrClose}>
      <div className="modalcontent formstack diffbody">
        {!result && (
          <div className="diffsources">
            <div>
              <strong>A · Original</strong>

              <span className="hint">
                {n(aRows)} filas · {n(doc.info.columns.length)} columnas
              </span>
              <b title={doc.info.path ?? doc.info.name}>{doc.info.name}</b>
              <span className="hint">Referencia para detectar cambios</span>
            </div>
            <div>
              <strong>B · Nueva versión</strong>
              {otherDoc && !otherError && (
                <span className="hint" role="status">
                  {otherDoc.info.status.ready
                      ? n(bRows) + ' filas · ' + n(otherDoc.info.columns.length) + ' columnas'
                      : 'Leyendo el archivo…'}
                </span>
              )}
              {otherDoc && (
                <select
                  aria-label="Comparar con"
                  disabled={!!busy}
                  title={otherDoc.info.path ?? otherDoc.info.name}
                  value={otherDoc.id}
                  onChange={(e) => {
                    const next = others.find((d) => d.id === Number(e.target.value))
                    if (next) selectOther(next)
                  }}
                >
                  {others.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.info.name}
                    </option>
                  ))}
                </select>
              )}
              <button
                type="button"
                className={otherDoc ? 'link' : 'btn primary'}
                disabled={!!busy}
                onClick={pickOther}
              >
                <FolderOpen />{' '}
                {busy === 'pick' ? 'Abriendo…' : otherDoc ? 'Abrir otro archivo…' : 'Abrir segundo archivo…'}
              </button>
            </div>
          </div>
        )}
        {error && (
          <div role="alert" className="validation">
            {error}
          </div>
        )}
        {otherError && (
          <div className="readwarning" role="alert">
            No se pudo leer el archivo B. {otherError} Elige otro archivo para continuar.
          </div>
        )}
        {otherDoc && !otherError && (
          <>
            {!result ? (
              <>
                <div className="readoptions diffoptions">
                  <label>
                    Emparejar por
                    <select
                      aria-label="Emparejar por"
                      value={keyColumn}
                      disabled={!!busy || detecting}
                      onChange={(e) => {
                        change({ ...settings, keys: e.target.value === '' ? [] : [Number(e.target.value)] })
                      }}
                    >
                      <option value="">Por posición de fila</option>
                      {keys.length > 1 && (
                        <option value="multiple" disabled>
                          {keyNames}
                        </option>
                      )}
                      {labelsA.map(
                        (name, i) =>
                          mapping[i] >= 0 && (
                            <option key={i} value={i}>
                              {name}
                            </option>
                          ),
                      )}
                    </select>
                  </label>
                  <label>
                    Informe
                    <select
                      aria-label="Modo de comparación"
                      value={disk ? 'disk' : 'quick'}
                      disabled={!!busy}
                      onChange={(e) => {
                        setDiskChoice(e.target.value === 'disk')
                        reset()
                      }}
                    >
                      <option value="quick">Rápido · hasta 500 diferencias</option>
                      <option value="disk">Completo · en disco</option>
                    </select>
                  </label>
                </div>
                <div className="hint" role="status">
                  {detecting ? (
                    otherReady ? (
                      <>
                        Buscando una clave única en ambos archivos…{' '}
                        <button type="button" className="link" onClick={() => skipDetection.current()}>
                          Elegir manualmente
                        </button>
                      </>
                    ) : (
                      'Esperando a que termine la lectura del archivo…'
                    )
                  ) : keys.length === 1 && keys[0] === detected ? (
                    'Clave detectada · ' + keyNames + '. Puedes cambiarla en «Emparejar por».'
                  ) : keys.length ? (
                    'Clave manual · ' + keyNames
                  ) : (
                    (detected === null ? 'No se ha confirmado una clave única. ' : '') +
                    'Se compararán las filas por posición. Comprueba que estén en el mismo orden.'
                  )}
                </div>
                {!detecting && paired > keys.length && (
                  <>
                    <div className="profiletools">
                      <b>Columnas a comparar ({fieldCount})</b>
                      <button
                        className="link"
                        disabled={!!busy}
                        onClick={() => change({ ...settings, fields: undefined })}
                      >
                        Seleccionar todas
                      </button>
                      <button
                        className="link"
                        disabled={!!busy}
                        onClick={() => change({ ...settings, fields: [] })}
                      >
                        Desmarcar comparaciones
                      </button>
                    </div>
                    <div className="diffchoices">
                      {labelsA.map(
                        (name, i) =>
                          mapping[i] >= 0 &&
                          !keys.includes(i) && (
                            <label key={i} className="check">
                              <input
                                type="checkbox"
                                aria-label={'Comparar ' + name}
                                disabled={!!busy}
                                checked={!selectedFields || selectedFields.has(i)}
                                onChange={(e) => {
                                  const fields = new Set(settings.fields ?? mapping.map((_, j) => j))
                                  if (e.target.checked) fields.add(i)
                                  else fields.delete(i)
                                  change({ ...settings, fields: [...fields] })
                                }}
                              />
                              {name}
                            </label>
                          ),
                      )}
                    </div>
                  </>
                )}
                {paired > 0 && !fieldCount && settings.fields && (
                  <div className="hint">
                    Selecciona al menos una columna en «Comparar» para buscar cambios de valores.
                  </div>
                )}
                {!paired && (
                  <div role="alert" className="readwarning">
                    No hay columnas emparejadas. Abre «Opciones avanzadas» y elige qué columnas comparar.
                  </div>
                )}
                <details className="advancedpanel" ref={panel}>
                  <summary>Opciones avanzadas · Claves y correspondencia de columnas</summary>
                  <fieldset disabled={!!busy || detecting}>
                    <ComparisonOptions
                      key={otherDoc.id}
                      a={doc}
                      b={otherDoc}
                      labelsA={labelsA}
                      settings={settings}
                      change={change}
                      disk={disk}
                      load={(r) => {
                        change(r.settings)
                        setDiskChoice(r.disk)
                      }}
                    />
                  </fieldset>
                </details>
                <div className="replacechecks diffactions">
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={caseSensitive}
                      disabled={!!busy}
                      onChange={(e) => {
                        change({ ...settings, caseSensitive: e.target.checked })
                      }}
                    />
                    Distinguir mayúsculas en los valores
                  </label>
                </div>
              </>
            ) : (
              <div className="diffactions diffsummary">
                <b title={doc.info.name + ' → ' + otherDoc.info.name}>
                  {doc.info.name} → {otherDoc.info.name}
                </b>
                <button className="btn" disabled={!!busy} onClick={reset}>
                  Cambiar configuración
                </button>
              </div>
            )}
            {result?.keyCapped && !result.repeatedKey && (
              <p>La comprobación de claves repetidas en B fue parcial. Usa el modo en disco para comprobarlas todas.</p>
            )}
            {result?.repeatedKey && (
              <div className="readwarning" role="alert">
                <AlertTriangle />
                <div>
                  <b>La clave «{keyNames}» se repite.</b> Folio empareja las coincidencias por orden de
                  aparición. Si cambia la clave, puede comparar filas distintas.
                  {review && (
                    <>
                      {' '}
                      «{labelsA[suggested]}» es única y coincide fila por fila en ambos
                      archivos.
                    </>
                  )}
                </div>
              </div>
            )}
            {review && (
              <div className="profiletools">
                <button
                  className="btn primary"
                  disabled={!!busy}
                  onClick={() =>
                    void runDiff({
                      ...settings,
                      keys: [suggested],
                      fields: settings.fields && [...new Set([...settings.fields, ...keys])],
                    })
                  }
                >
                  Comparar por {labelsA[suggested]}
                </button>
                <button className="btn" onClick={() => setKeepKeys(true)}>
                  Ver resultado con la clave repetida
                </button>
              </div>
            )}
            {result && !review && (
              <div className="hint">
                {keys.length ? 'Clave utilizada · ' + keyNames : 'Filas emparejadas por posición'} ·{' '}
                {fieldCount} {fieldCount === 1 ? 'columna comparada' : 'columnas comparadas'}
              </div>
            )}
            {result && !review && (
              <div className="diffactions">
                {total === 0 && <span role="status">No hay diferencias en las columnas comparadas.</span>}
                {shown.length > 0 && (
                  <button type="button" className="btn" disabled={!!busy} onClick={() => void copyTsv()}>
                    {copied ? 'Copiado' : archive ? 'Copiar página TSV' : 'Copiar TSV'}
                  </button>
                )}
                {count > 0 && (
                  <button
                    type="button"
                    className="btn primary"
                    disabled={!!busy}
                    onClick={() => void saveReport(false, true)}
                  >
                    {filter === 'all' ? 'Exportar todo a CSV' : 'Exportar filtro a CSV'}
                  </button>
                )}
                {archive && count > 0 && (
                  <button type="button" className="btn" disabled={!!busy} onClick={() => void saveReport()}>
                    {filter === 'all' ? 'Exportar todo a TSV' : 'Exportar filtro a TSV'}
                  </button>
                )}
              </div>
            )}
            {archive && !review && total > 0 && (
              <button
                type="button"
                className="link planlink"
                disabled={!!busy}
                onClick={() => void saveReport(true)}
              >
                Guardar plan de conciliación completo (A → B) · JSONL
              </button>
            )}
            {running && (
              <div className="diffprogress" role="status">
                <progress
                  aria-label="Progreso"
                  max={Math.max(1, steps)}
                  value={work ? Math.min(work, steps) : undefined}
                />
                {canceling
                  ? 'Cancelando…'
                  : busy === 'export'
                    ? 'Exportando…'
                    : disk && keyColumn && work < aRows + bRows
                      ? 'Verificando claves…'
                      : 'Comparando…'}
                {work > 0 && ' ' + Math.floor((100 * Math.min(work, steps)) / Math.max(1, steps)) + ' %'}
              </div>
            )}
            {saved && (
              <div role="status" className="replacepreview">
                {saved}
              </div>
            )}
            {result && !review && (
              <>
                <div className="statsgrid">
                  {(
                    [
                      ['Añadidas', result.added],
                      ['Eliminadas', result.removed],
                      ['Modificadas', result.modified],
                      ['Sin cambios', result.unchanged],
                    ] as const
                  ).map(([label, value]) => (
                    <div className="statcard" key={label}>
                      <span>{label}</span>
                      <b>{n(value)}</b>
                    </div>
                  ))}
                </div>
                {(result.onlyInA.length > 0 ||
                  result.onlyInB.length > 0 ||
                  (result.ignoredColumns?.length ?? 0) > 0) && (
                  <div className="hint">
                    {result.onlyInA.length > 0 &&
                      'Solo en ' + doc.info.name + ': ' + result.onlyInA.join(', ') + '. '}
                    {result.onlyInB.length > 0 &&
                      'Solo en ' + otherDoc.info.name + ': ' + result.onlyInB.join(', ') + '. '}
                    {(result.ignoredColumns?.length ?? 0) > 0 &&
                      'Excluidas: ' + result.ignoredColumns!.join(', ') + '.'}
                  </div>
                )}
                {result.samplesCapped && (
                  <div className="readwarning" role="alert">
                    <AlertTriangle />
                    Se muestran las primeras 500 diferencias. El CSV incluye todas las diferencias del filtro
                    elegido.
                  </div>
                )}
                {total > 0 && (
                  <>
                    <div className="difffilters">
                      {filters.map(([k, label]) => (
                        <button
                          key={k}
                          type="button"
                          disabled={!!busy}
                          aria-pressed={filter === k}
                          className={'btn' + (filter === k ? ' on' : '')}
                          onClick={() => void go(k, 0)}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                    {archive && count > 0 && (
                      <form
                        className="diffpager"
                        key={filter + '-' + start}
                        onSubmit={(e) => {
                          e.preventDefault()
                          const raw = Number(new FormData(e.currentTarget).get('page'))
                          const totalPages = Math.floor(last / pageSize) + 1
                          const page = Number.isFinite(raw)
                            ? Math.min(totalPages, Math.max(1, Math.trunc(raw)))
                            : 1
                          void go(filter, (page - 1) * pageSize)
                        }}
                      >
                        <span>
                          {n(start + 1)}–{n(start + shown.length)} de {n(count)}
                        </span>
                        <button
                          type="button"
                          className="btn"
                          aria-label="Página anterior"
                          disabled={!!busy || start === 0}
                          onClick={() => void go(filter, start - pageSize)}
                        >
                          <ChevronLeft />
                        </button>
                        <label>
                          Página{' '}
                          <input
                            aria-label="Página de diferencias"
                            name="page"
                            type="number"
                            min={1}
                            max={last / pageSize + 1}
                            required
                            disabled={!!busy}
                            defaultValue={start / pageSize + 1}
                          />
                        </label>
                        <span>de {n(last / pageSize + 1)}</span>
                        <button type="submit" className="btn" disabled={!!busy}>
                          Ir
                        </button>
                        <button
                          type="button"
                          className="btn"
                          aria-label="Página siguiente"
                          disabled={!!busy || start >= last}
                          onClick={() => void go(filter, start + pageSize)}
                        >
                          <ChevronRight />
                        </button>
                      </form>
                    )}
                    {shown.length === 0 ? (
                      <div className="hint">
                        Sin diferencias de este tipo{archive ? '' : ' en la muestra'}.
                      </div>
                    ) : (
                      <div className="grouptablewrap" key={filter + '-' + start + '-rows'}>
                        <table className="grouptable comparedtable">
                          <thead>
                            <tr>
                              <th style={{ width: '25%' }}>Tipo y clave</th>
                              <th>A · {doc.info.name}</th>
                              <th>B · {otherDoc.info.name}</th>
                            </tr>
                          </thead>
                          <tbody>
                            {shown.map((row, i) => (
                              <ComparedRow
                                key={i}
                                a={doc}
                                b={otherDoc}
                                labelsA={labelsA}
                                labelsB={labelsB}
                                row={row}
                                result={result}
                                onJump={busy ? undefined : onJump}
                              />
                            ))}
                          </tbody>
                        </table>
                      </div>
                    )}
                  </>
                )}
              </>
            )}
          </>
        )}
      </div>
      <footer>
        <button
          className={result ? 'btn primary' : 'btn'}
          disabled={busy === 'page' || busy === 'pick' || canceling}
          onClick={cancelOrClose}
        >
          {running || !result ? 'Cancelar' : 'Listo'}
        </button>
        {otherDoc && !result && (
          <button
            type="button"
            className="btn primary"
            disabled={
              !!busy ||
              detecting ||
              !otherDoc.info.status.ready ||
              !!otherDoc.info.status.error ||
              !paired ||
              (!!settings.fields && !fieldCount)
            }
            onClick={() => void runDiff()}
          >
            {busy === 'compare' ? 'Comparando…' : 'Comparar'}
          </button>
        )}
      </footer>
    </Dialog>
  )
}
