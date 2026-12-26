import { automatic, asRules, ComparisonOptions, ComparedRow, type Settings } from './ComparisonOptions'
import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, ChevronLeft, ChevronRight, GitCompareArrows } from 'lucide-react'
import { Dialog } from './controls'
import { type DiffResult, type DiffRow, type Doc, type Status, n, request, tsvLine } from './model'

type Filter = 'all' | DiffRow['kind']
type DiskPage = { report: number; pageSize: number; rows: DiffRow[] }
type Activity = 'compare' | 'export' | 'patch' | 'page' | null
const labels = { added: 'Añadida', removed: 'Eliminada', modified: 'Modificada' }
const filters = [
  ['all', 'Todas'],
  ['modified', 'Modificadas'],
  ['added', 'Añadidas'],
  ['removed', 'Eliminadas'],
] as const

export function CompareDialog({
  doc,
  docs,
  onPickOther,
  onJump,
  close,
}: {
  doc: Doc
  docs: Doc[]
  onPickOther: () => void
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
    setArchive(null)
    setStart(0)
    setFilter('all')
  }

  function change(next: Settings) {
    setSettings(next)
    reset()
  }

  async function runDiff() {
    if (!otherDoc || busy) return
    reset()
    setBusy('compare')
    setWork(0)
    try {
      const params = {
        id: doc.id,
        other: otherDoc.id,
        options: { caseSensitive },
        rules: asRules(settings),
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
    const lines = ['Tipo\tClave\tCambios']
    for (const row of shown) {
      const detail = row.changes.map((c) => c.column + ': ' + c.before + ' -> ' + c.after).join('; ')
      lines.push(tsvLine([labels[row.kind], row.key, detail]))
    }
    try {
      await navigator.clipboard.writeText(lines.join('\n'))
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1800)
    } catch (e) {
      setError(String(e))
    }
  }

  async function saveReport(patch = false) {
    if (!archive || busy) return
    setSaved('')
    setError('')
    setWork(0)
    setBusy(patch ? 'patch' : 'export')
    try {
      const path = await invoke<string | null>('export_diff', {
        report,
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
    <Dialog
      wide
      title={otherDoc ? 'Comparar «' + doc.info.name + '»' : 'Comparar archivos'}
      icon={<GitCompareArrows />}
      close={cancelOrClose}
    >
      <div className="modalcontent formstack diffbody">
        {!otherDoc ? (
          <>
            <div className="hint">Abre un segundo archivo para compararlo con «{doc.info.name}».</div>
            <div>
              <button
                type="button"
                className="btn primary"
                onClick={() => {
                  close()
                  onPickOther()
                }}
              >
                Abrir archivo…
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="readoptions diffoptions">
              <label>
                Comparar con
                <select
                  aria-label="Comparar con"
                  disabled={!!busy}
                  value={String(otherDoc.id)}
                  onChange={(e) => {
                    setOtherId(Number(e.target.value))
                    setSettings(
                      automatic(
                        doc,
                        others.find((d) => d.id === Number(e.target.value)),
                      ),
                    )
                    setDiskChoice(undefined)
                    reset()
                  }}
                >
                  {others.map((d) => (
                    <option key={d.id} value={String(d.id)}>
                      {d.info.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Emparejar por
                <select
                  aria-label="Emparejar por"
                  value={keyColumn}
                  disabled={!!busy}
                  onChange={(e) => {
                    change({ ...settings, keys: e.target.value === '' ? [] : [Number(e.target.value)] })
                  }}
                >
                  <option value="">Por posición de fila</option>
                  {keys.length > 1 && (
                    <option value="multiple" disabled>
                      Clave compuesta ({keys.length})
                    </option>
                  )}
                  {doc.info.columns.map(
                    (c, i) =>
                      mapping[i] >= 0 && (
                        <option key={i} value={i}>
                          {c.name}
                        </option>
                      ),
                  )}
                </select>
              </label>
              <label>
                Modo
                <select
                  aria-label="Modo de comparación"
                  value={disk ? 'disk' : 'quick'}
                  disabled={!!busy}
                  onChange={(e) => {
                    setDiskChoice(e.target.value === 'disk')
                    reset()
                  }}
                >
                  <option value="quick">Rápido</option>
                  <option value="disk">En disco · sin límite de filas</option>
                </select>
              </label>
            </div>
            <details className="advancedpanel" ref={panel}>
              <summary>
                Opciones avanzadas · {mapping.filter((i) => i >= 0).length} columnas · {keys.length} claves
              </summary>
              <fieldset disabled={!!busy}>
                <ComparisonOptions
                  key={otherDoc.id}
                  a={doc}
                  b={otherDoc}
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
            {!result && (
              <div className="hint">
                {disk
                  ? 'Compara los dos archivos completos en este equipo. Usa espacio temporal en disco hasta que cierres el informe. Puedes consultar y exportar todas las diferencias.'
                  : 'Compara ambos archivos completos. Muestra hasta 500 diferencias y admite 200.000 filas en el primer archivo al emparejar por clave.'}
              </div>
            )}
            <div className="replacechecks diffactions">
              <label className="check">
                <input
                  type="checkbox"
                  checked={caseSensitive}
                  disabled={!!busy}
                  onChange={(e) => {
                    const auto = automatic(doc, otherDoc, caseSensitive).mapping
                    const useAuto = mapping.every((v, i) => v === auto[i])
                    const next = useAuto ? automatic(doc, otherDoc, e.target.checked).mapping : mapping
                    change({
                      ...settings,
                      caseSensitive: e.target.checked,
                      mapping: next,
                      keys: keys.filter((i) => next[i] >= 0),
                    })
                  }}
                />
                Distinguir mayúsculas
              </label>
              <button type="button" className="btn primary" disabled={!!busy} onClick={() => void runDiff()}>
                {busy === 'compare' ? 'Comparando…' : 'Comparar'}
              </button>
              {shown.length > 0 && (
                <button type="button" className="btn" disabled={!!busy} onClick={() => void copyTsv()}>
                  {copied ? 'Copiado' : archive ? 'Copiar página TSV' : 'Copiar TSV'}
                </button>
              )}
              {archive && count > 0 && (
                <button type="button" className="btn" disabled={!!busy} onClick={() => void saveReport()}>
                  {filter === 'all' ? 'Exportar todo a TSV' : 'Exportar filtro a TSV'}
                </button>
              )}
            </div>
            {archive && total > 0 && (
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
                      ? 'Ordenando en disco…'
                      : 'Comparando…'}
                {work > 0 && ' ' + Math.floor((100 * Math.min(work, steps)) / Math.max(1, steps)) + ' %'}
              </div>
            )}
            {error && (
              <div role="alert" className="validation">
                {error}
              </div>
            )}
            {saved && (
              <div role="status" className="replacepreview">
                {saved}
              </div>
            )}
            {result && (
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
                    Se muestran las primeras 500 diferencias. Elige «En disco» para consultar o exportar el
                    informe completo.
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
        <button className="btn primary" disabled={busy === 'page' || canceling} onClick={cancelOrClose}>
          {running ? 'Cancelar' : 'Listo'}
        </button>
      </footer>
    </Dialog>
  )
}
