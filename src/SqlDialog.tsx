import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, CircleHelp, Database } from 'lucide-react'
import { filterSuggestion, quoteIdent, SqlHelp, TableLimit, type TableFilter } from './SqlHelp'
import { Dialog } from './controls'
import { type Doc, type SqlResult, type SqlTableInfo, n, request, tsvLine } from './model'

const HISTORY_KEY = 'sql_history'
const MAX_HISTORY = 20
const PAGE_SIZE = 100

function loadHistory(): string[] {
  try {
    const raw = localStorage.getItem(HISTORY_KEY)
    if (!raw) return []
    const parsed = JSON.parse(raw)
    if (!Array.isArray(parsed)) return []
    return parsed
      .filter((x): x is string => typeof x === 'string' && x.trim().length > 0)
      .slice(0, MAX_HISTORY)
  } catch {
    return []
  }
}

function saveHistory(items: string[]) {
  try {
    localStorage.setItem(HISTORY_KEY, JSON.stringify(items.slice(0, MAX_HISTORY)))
  } catch {
    // Ignore storage quota errors cleanly.
  }
}

export function SqlDialog({
  doc,
  onFilter,
  onOpenResult,
  close,
}: {
  doc: Doc
  onFilter: TableFilter
  onOpenResult: (path: string) => void
  close: () => void
}) {
  const [tables, setTables] = useState<SqlTableInfo[]>([])
  const [sql, setSql] = useState('')
  const [helpOpen, setHelpOpen] = useState(false)
  const suggestion = filterSuggestion(sql, tables)
  const [result, setResult] = useState<SqlResult | null>(null)
  const [page, setPage] = useState(0)
  const [busy, setBusy] = useState(false)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [message, setMessage] = useState('')
  const [exportedPath, setExportedPath] = useState<string | null>(null)
  const [history, setHistory] = useState<string[]>(() => loadHistory())
  const editorRef = useRef<HTMLTextAreaElement>(null)
  const alive = useRef(true)
  const seq = useRef(0)

  useEffect(() => {
    alive.current = true
    request<SqlTableInfo[]>('sql_tables', { id: doc.id })
      .then((list) => {
        if (!alive.current) return
        setTables(list)
        if (list.length > 0) {
          setSql((prev) => (prev.trim() ? prev : `SELECT * FROM ${quoteIdent(list[0].alias)} LIMIT 50`))
        }
      })
      .catch((e) => {
        if (alive.current) setError(String(e))
      })
    return () => {
      alive.current = false
    }
  }, [doc.id])

  const cancelOrClose = () => {
    if (!busy) {
      close()
      return
    }
    if (canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      if (alive.current) {
        setError(String(e))
        setCanceling(false)
      }
    })
  }

  const edit = (query: string) => {
    setSql(query)
    setError('')
    setMessage('')
    setExportedPath(null)
    setResult(null)
  }

  const applyQuery = (query: string) => {
    edit(query)
    setHelpOpen(false)
    editorRef.current?.focus()
  }

  const insertSnippet = (snippet: string) => {
    if (busy) return
    const el = editorRef.current
    if (!el) {
      setSql((prev) => (prev ? `${prev} ${snippet}` : snippet))
      return
    }
    const start = el.selectionStart ?? sql.length
    const end = el.selectionEnd ?? sql.length
    // Place the caret now so the next keystroke cannot race a deferred selection.
    el.setRangeText(snippet, start, end, 'end')
    edit(el.value)
    el.focus()
  }

  const pushHistory = (query: string) => {
    const trimmed = query.trim()
    if (!trimmed) return
    setHistory((prev) => {
      const next = [trimmed, ...prev.filter((item) => item !== trimmed)].slice(0, MAX_HISTORY)
      saveHistory(next)
      return next
    })
  }

  const run = async () => {
    if (busy) return
    const trimmed = sql.trim()
    if (suggestion) {
      setError('Falta la tabla antes del filtro. Revisa la sugerencia del editor.')
      return
    }
    if (!trimmed) {
      setError('Escribe una consulta SELECT.')
      return
    }
    const ticket = ++seq.current
    setBusy(true)
    setCanceling(false)
    setError('')
    setMessage('')
    setExportedPath(null)
    try {
      const res = await request<SqlResult>('sql_query', { id: doc.id, sql: trimmed })
      if (!alive.current || seq.current !== ticket) return
      setResult(res)
      setPage(0)
      pushHistory(trimmed)
    } catch (e) {
      if (alive.current && seq.current === ticket) setError(String(e))
    } finally {
      if (alive.current && seq.current === ticket) {
        setBusy(false)
        setCanceling(false)
      }
    }
  }

  const copyTsv = async () => {
    if (!result || busy) return
    try {
      const text = [tsvLine(result.columns), ...result.rows.map(tsvLine)].join('\n')
      await navigator.clipboard.writeText(text)
      if (alive.current) setMessage(`Copiadas ${n(result.rows.length)} filas como TSV.`)
    } catch (e) {
      if (alive.current) setError(`No se pudo copiar: ${String(e)}`)
    }
  }

  const exportFile = async (format: 'csv' | 'json') => {
    if (busy) return
    const trimmed = sql.trim()
    if (!trimmed) return
    const ticket = ++seq.current
    setBusy(true)
    setCanceling(false)
    setError('')
    setMessage('')
    setExportedPath(null)
    try {
      const res = await invoke<{ path: string; count: number } | null>('export_sql', {
        id: doc.id,
        sql: trimmed,
        format,
      })
      if (!alive.current || seq.current !== ticket || !res) return
      setExportedPath(res.path)
      setMessage(`Exportadas ${n(res.count)} filas a ${res.path}.`)
    } catch (e) {
      if (alive.current && seq.current === ticket) setError(String(e))
    } finally {
      if (alive.current && seq.current === ticket) {
        setBusy(false)
        setCanceling(false)
      }
    }
  }

  const samples: { label: string; query: string }[] = []
  if (tables.length > 0) {
    const t0 = tables[0]
    const a0 = quoteIdent(t0.alias)
    samples.push({ label: 'Primeras 50 filas', query: `SELECT * FROM ${a0} LIMIT 50` })
    if (t0.columns.length > 0) {
      const c0 = quoteIdent(t0.columns[0])
      samples.push({
        label: `Agrupar por ${t0.columns[0]}`,
        query: `SELECT ${c0}, COUNT(*) AS total FROM ${a0} GROUP BY ${c0} ORDER BY total DESC LIMIT 50`,
      })
    }
    if (tables.length >= 2) {
      const t1 = tables[1]
      const a1 = quoteIdent(t1.alias)
      const k0 = t0.columns[0] ? quoteIdent(t0.columns[0]) : 'id'
      const k1 = t1.columns[0] ? quoteIdent(t1.columns[0]) : 'id'
      samples.push({
        label: `JOIN ${t0.alias} + ${t1.alias}`,
        query: `SELECT ${a0}.*, ${a1}.* FROM ${a0} INNER JOIN ${a1} ON ${a0}.${k0} = ${a1}.${k1} LIMIT 100`,
      })
    }
  }

  const totalPages = result ? Math.max(1, Math.ceil(result.rows.length / PAGE_SIZE)) : 1
  const safePage = Math.min(page, totalPages - 1)
  const pageStart = safePage * PAGE_SIZE
  const visibleRows = result ? result.rows.slice(pageStart, pageStart + PAGE_SIZE) : []

  return (
    <Dialog title="Consola SQL" icon={<Database />} wide close={cancelOrClose}>
      <div className="modalcontent formstack">
        {tables.length > 0 && (
          <div className="sqltables" aria-label="Tablas disponibles">
            {tables.map((t) => (
              <div key={t.id} className="sqltable">
                <div className="sqltablehead">
                  <button
                    type="button"
                    className="btn chip"
                    disabled={busy}
                    title={`Insertar tabla ${t.alias} (${t.name})`}
                    onClick={() => insertSnippet(quoteIdent(t.alias))}
                  >
                    <strong>{t.alias}</strong>
                  </button>
                  <span className="hint">
                    {t.name} · {n(t.rows)} filas
                    {t.rows > t.rowLimit && <strong> · Límite SQL de {n(t.rowLimit)} filas</strong>}
                  </span>
                </div>
                <div className="formulachips">
                  {t.columns.map((c, ci) => (
                    <button
                      key={`${ci}-${c}`}
                      type="button"
                      className="btn chip"
                      disabled={busy}
                      title={`Insertar ${t.alias}.${c}`}
                      onClick={() =>
                        insertSnippet(
                          tables.length > 1 ? `${quoteIdent(t.alias)}.${quoteIdent(c)}` : quoteIdent(c),
                        )
                      }
                    >
                      {c}
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}

        <div className="sqlbar">
          {samples.length > 0 && (
            <label>
              Ejemplo
              <select
                aria-label="Consulta de ejemplo"
                disabled={busy}
                value=""
                onChange={(e) => {
                  const found = samples.find((s) => s.label === e.target.value)
                  if (found) applyQuery(found.query)
                }}
              >
                <option value="">Elegir ejemplo…</option>
                {samples.map((s) => (
                  <option key={s.label} value={s.label}>
                    {s.label}
                  </option>
                ))}
              </select>
            </label>
          )}
          {history.length > 0 && (
            <label>
              Historial
              <select
                aria-label="Historial SQL"
                disabled={busy}
                value=""
                onChange={(e) => {
                  if (e.target.value) applyQuery(e.target.value)
                }}
              >
                <option value="">Consultas recientes…</option>
                {history.map((h, i) => (
                  <option key={i} value={h}>
                    {h.length > 70 ? h.slice(0, 69) + '…' : h}
                  </option>
                ))}
              </select>
            </label>
          )}
          {tables.length > 0 && (
            <button
              type="button"
              className={'btn sqlhelpbtn' + (helpOpen ? ' on' : '')}
              aria-expanded={helpOpen}
              onClick={() => setHelpOpen(!helpOpen)}
            >
              <CircleHelp /> Ayuda SQL
            </button>
          )}
        </div>
        {helpOpen && tables.length > 0 && (
          <SqlHelp activeId={doc.id} onFilter={onFilter} tables={tables} busy={busy} apply={applyQuery} />
        )}

        <label>
          Consulta SQL (solo lectura · ⌘/Ctrl+Enter para ejecutar)
          <textarea
            ref={editorRef}
            data-initial
            className="formulaeditor"
            rows={5}
            readOnly={busy}
            aria-label="Editor SQL"
            spellCheck={false}
            placeholder="SELECT * FROM tabla LIMIT 50"
            value={sql}
            onChange={(e) => edit(e.target.value)}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                e.preventDefault()
                void run()
              }
            }}
          />
        </label>

        {suggestion && (
          <div className="sqlhelp" role="status">
            <span>
              Después de <b>FROM</b> va la tabla. Para filtrar, usa <b>WHERE</b>, un solo <b>=</b> y el texto
              entre comillas simples.
            </span>
            <code className="sqlpreview">{suggestion.query}</code>
            <TableLimit
              table={suggestion.table}
              column={suggestion.index}
              value={suggestion.value}
              busy={busy}
              onFilter={suggestion.table.id === doc.id ? onFilter : undefined}
            />
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() => applyQuery(suggestion.query)}
            >
              Aplicar sugerencia
            </button>
          </div>
        )}

        <div className="replacechecks diffactions">
          <button type="button" className="btn primary" disabled={busy} onClick={() => void run()}>
            {busy ? 'Ejecutando…' : 'Ejecutar'}
          </button>
          <button type="button" className="btn" disabled={busy || !result} onClick={() => void copyTsv()}>
            Copiar TSV
          </button>
          <button
            type="button"
            className="btn"
            disabled={busy || !sql.trim()}
            onClick={() => void exportFile('csv')}
          >
            Exportar CSV
          </button>
          <button
            type="button"
            className="btn"
            disabled={busy || !sql.trim()}
            onClick={() => void exportFile('json')}
          >
            Exportar JSON
          </button>
          {exportedPath && (
            <button
              type="button"
              className="link"
              disabled={busy}
              onClick={() => {
                onOpenResult(exportedPath)
                close()
              }}
            >
              Abrir en pestaña nueva
            </button>
          )}
        </div>

        {error && (
          <div role="alert" className="validation">
            {error}
          </div>
        )}
        {message && (
          <div role="status" className="replacepreview">
            {message}
          </div>
        )}

        {result && (
          <>
            <div className="statsgrid">
              <div className="statcard">
                <span>Filas totales</span>
                <b>{n(result.totalRows)}</b>
              </div>
              <div className="statcard">
                <span>Columnas</span>
                <b>{n(result.columns.length)}</b>
              </div>
              <div className="statcard">
                <span>Tiempo</span>
                <b>{n(result.elapsedMs)} ms</b>
              </div>
            </div>
            {result.truncated && (
              <div className="readwarning" role="status">
                <AlertTriangle />
                Se muestran las primeras {n(result.rows.length)} de {n(result.totalRows)} filas. Usa Exportar
                CSV o JSON para guardar el 100%.
              </div>
            )}
            {totalPages > 1 && (
              <div className="replacechecks diffactions">
                <span className="hint">
                  Filas {n(pageStart + 1)}–{n(pageStart + visibleRows.length)} de {n(result.rows.length)}
                </span>
                <button
                  type="button"
                  className="btn"
                  disabled={safePage === 0}
                  onClick={() => setPage((p) => Math.max(0, p - 1))}
                >
                  Anterior
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={safePage >= totalPages - 1}
                  onClick={() => setPage((p) => Math.min(totalPages - 1, p + 1))}
                >
                  Siguiente
                </button>
              </div>
            )}
            <div className="grouptablewrap">
              <table className="grouptable">
                <thead>
                  <tr>
                    {result.columns.map((c, i) => (
                      <th key={`${i}-${c}`}>{c}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {visibleRows.length === 0 ? (
                    <tr>
                      <td colSpan={Math.max(1, result.columns.length)} className="hint">
                        La consulta no devolvió filas.
                      </td>
                    </tr>
                  ) : (
                    visibleRows.map((r, ri) => (
                      <tr key={pageStart + ri}>
                        {result.columns.map((_, ci) => (
                          <td key={ci}>{r[ci] ?? ''}</td>
                        ))}
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </>
        )}
      </div>
      <footer>
        <button className="btn" disabled={canceling} onClick={cancelOrClose}>
          {busy ? 'Cancelar' : 'Cerrar'}
        </button>
      </footer>
    </Dialog>
  )
}
