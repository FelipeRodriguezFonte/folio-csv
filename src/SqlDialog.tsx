import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, Database } from 'lucide-react'
import { Dialog } from './controls'
import {
  type Doc,
  type SqlResult,
  type SqlTableInfo,
  n,
  request,
  tsvLine,
} from './model'

const HISTORY_KEY = 'sql_history'
const MAX_HISTORY = 20

function quoteIdent(name: string): string {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) ? name : '"' + name.replaceAll('"', '""') + '"'
}

function loadHistory(): string[] {
  try {
    const raw = localStorage.getItem(HISTORY_KEY)
    if (!raw) return []
    const parsed = JSON.parse(raw)
    if (!Array.isArray(parsed)) return []
    return parsed.filter((x): x is string => typeof x === 'string' && x.trim().length > 0).slice(0, MAX_HISTORY)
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
  onOpenResult,
  close,
}: {
  doc: Doc
  docs: Doc[]
  onOpenResult: (path: string) => void
  close: () => void
}) {
  const [tables, setTables] = useState<SqlTableInfo[]>([])
  const [sql, setSql] = useState('')
  const [result, setResult] = useState<SqlResult | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [message, setMessage] = useState('')
  const [exportedPath, setExportedPath] = useState<string | null>(null)
  const [history, setHistory] = useState<string[]>(() => loadHistory())
  const editorRef = useRef<HTMLTextAreaElement>(null)

  useEffect(() => {
    let alive = true
    request<SqlTableInfo[]>('sql_tables', { id: doc.id })
      .then((list) => {
        if (!alive) return
        setTables(list)
        if (list.length > 0) {
          setSql((prev) => (prev.trim() ? prev : `SELECT * FROM ${quoteIdent(list[0].alias)} LIMIT 50`))
        }
      })
      .catch((e) => {
        if (alive) setError(String(e))
      })
    return () => {
      alive = false
    }
  }, [doc.id])

  const insertSnippet = (snippet: string) => {
    const el = editorRef.current
    if (!el) {
      setSql((prev) => (prev ? `${prev} ${snippet}` : snippet))
      return
    }
    const start = el.selectionStart ?? sql.length
    const end = el.selectionEnd ?? sql.length
    const next = sql.slice(0, start) + snippet + sql.slice(end)
    setSql(next)
    requestAnimationFrame(() => {
      el.focus()
      el.setSelectionRange(start + snippet.length, start + snippet.length)
    })
  }

  const pushHistory = (query: string) => {
    const trimmed = query.trim()
    if (!trimmed) return
    const next = [trimmed, ...history.filter((item) => item !== trimmed)].slice(0, MAX_HISTORY)
    setHistory(next)
    saveHistory(next)
  }

  const run = async () => {
    const trimmed = sql.trim()
    if (!trimmed) {
      setError('Escribe una consulta SELECT.')
      return
    }
    setBusy(true)
    setError('')
    setMessage('')
    setExportedPath(null)
    try {
      const res = await request<SqlResult>('sql_query', { id: doc.id, sql: trimmed })
      setResult(res)
      pushHistory(trimmed)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }

  const copyTsv = async () => {
    if (!result) return
    try {
      const text = [tsvLine(result.columns), ...result.rows.map(tsvLine)].join('\n')
      await navigator.clipboard.writeText(text)
      setMessage(`Copiadas ${n(result.rows.length)} filas como TSV.`)
    } catch (e) {
      setError(`No se pudo copiar: ${String(e)}`)
    }
  }

  const exportFile = async (format: 'csv' | 'json') => {
    const trimmed = sql.trim()
    if (!trimmed) return
    setBusy(true)
    setError('')
    setMessage('')
    setExportedPath(null)
    try {
      const res = await invoke<{ path: string; count: number } | null>('export_sql', {
        id: doc.id,
        sql: trimmed,
        format,
      })
      if (res) {
        setExportedPath(res.path)
        setMessage(`Exportadas ${n(res.count)} filas a ${res.path}.`)
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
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

  return (
    <Dialog title="Consola SQL" icon={<Database />} wide close={close}>
      <div className="modalcontent formstack">
        {tables.length > 0 && (
          <div className="sqltables" aria-label="Tablas disponibles">
            {tables.map((t) => (
              <div key={t.id} className="sqltable">
                <div className="sqltablehead">
                  <button
                    type="button"
                    className="btn chip"
                    title={`Insertar tabla ${t.alias} (${t.name})`}
                    onClick={() => insertSnippet(quoteIdent(t.alias))}
                  >
                    <strong>{t.alias}</strong>
                  </button>
                  <span className="hint">
                    {t.name} · {n(t.rows)} filas
                  </span>
                </div>
                <div className="formulachips">
                  {t.columns.map((c) => (
                    <button
                      key={c}
                      type="button"
                      className="btn chip"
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
                value=""
                onChange={(e) => {
                  const found = samples.find((s) => s.label === e.target.value)
                  if (found) setSql(found.query)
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
                value=""
                onChange={(e) => {
                  if (e.target.value) setSql(e.target.value)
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
        </div>

        <label>
          Consulta SQL (solo lectura · ⌘/Ctrl+Enter para ejecutar)
          <textarea
            ref={editorRef}
            data-initial
            className="formulaeditor"
            rows={5}
            aria-label="Editor SQL"
            spellCheck={false}
            placeholder="SELECT * FROM tabla LIMIT 50"
            value={sql}
            onChange={(e) => setSql(e.target.value)}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                e.preventDefault()
                void run()
              }
            }}
          />
        </label>

        <div className="replacechecks diffactions">
          <button type="button" className="btn primary" disabled={busy} onClick={() => void run()}>
            {busy ? 'Ejecutando…' : 'Ejecutar'}
          </button>
          <button
            type="button"
            className="btn"
            disabled={busy || !result}
            onClick={() => void copyTsv()}
          >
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
                Se muestran las primeras {n(result.rows.length)} de {n(result.totalRows)} filas. Usa Exportar CSV o JSON para guardar el 100%.
              </div>
            )}
            <div className="grouptablewrap">
              <table className="grouptable">
                <thead>
                  <tr>
                    {result.columns.map((c, i) => (
                      <th key={i}>{c}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {result.rows.length === 0 ? (
                    <tr>
                      <td colSpan={Math.max(1, result.columns.length)} className="hint">
                        La consulta no devolvió filas.
                      </td>
                    </tr>
                  ) : (
                    result.rows.map((r, ri) => (
                      <tr key={ri}>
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
        <button className="btn" onClick={close}>
          Cerrar
        </button>
      </footer>
    </Dialog>
  )
}
