import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Combine,
  GitMerge,
  Plus,
  Scissors,
  Trash2,
} from 'lucide-react'
import { Dialog } from './controls'
import {
  type ConcatMode,
  type ConcatPreview,
  type ConcatRequest,
  type ConcatResult,
  type Doc,
  type JoinKind,
  type JoinPreview,
  type JoinRequest,
  type JoinResult,
  type SplitMode,
  type SplitPreview,
  type SplitRequest,
  type SplitResult,
  type Status,
  n,
  request,
} from './model'

type KeyPair = { left: number; right: number }

function defaultRightSelection(other: Doc | undefined, rightKeys: number[]): number[] {
  if (!other) return []
  const keySet = new Set(rightKeys)
  return other.info.columns.map((_, i) => i).filter((i) => !keySet.has(i))
}

function autoKeyPair(a: Doc, b: Doc | undefined): KeyPair {
  if (!b) return { left: 0, right: 0 }
  const bNames = b.info.columns.map((c) => c.name.toLowerCase())
  for (let i = 0; i < a.info.columns.length; i++) {
    const idx = bNames.indexOf(a.info.columns[i].name.toLowerCase())
    if (idx !== -1) return { left: i, right: idx }
  }
  return { left: 0, right: 0 }
}

export function JoinDialog({
  doc,
  docs,
  onPickOther,
  onOpenResult,
  close,
}: {
  doc: Doc
  docs: Doc[]
  onPickOther: () => void
  onOpenResult: (path: string) => void
  close: () => void
}) {
  const others = docs.filter((d) => d.id !== doc.id)
  const [otherId, setOtherId] = useState<number>(others[0]?.id ?? 0)
  const otherDoc = others.find((d) => d.id === otherId) ?? others[0]
  const [kind, setKind] = useState<JoinKind>('inner')
  const [keys, setKeys] = useState<KeyPair[]>(() => [autoKeyPair(doc, others[0])])
  const [caseSensitive, setCaseSensitive] = useState(false)
  const [trimKeys, setTrimKeys] = useState(false)
  const [rightCols, setRightCols] = useState<number[]>(() =>
    defaultRightSelection(others[0], [autoKeyPair(doc, others[0]).right]),
  )
  const [suffixB, setSuffixB] = useState('_B')
  const [format, setFormat] = useState<'csv' | 'tsv'>('csv')
  const [bom, setBom] = useState(false)
  const [openAfter, setOpenAfter] = useState(true)
  const [preview, setPreview] = useState<JoinPreview | null>(null)
  const [busy, setBusy] = useState<'preview' | 'export' | null>(null)
  const [work, setWork] = useState(0)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState('')

  useEffect(() => {
    if (!busy) return
    let stale = false
    let timer: number
    async function poll() {
      try {
        const status = await request<Status>('status', { id: doc.id })
        if (!stale) setWork(status.work)
      } catch {
        // Active operation reports errors.
      }
      if (!stale) timer = window.setTimeout(poll, 450)
    }
    timer = window.setTimeout(poll, 450)
    return () => {
      stale = true
      window.clearTimeout(timer)
    }
  }, [busy, doc.id])

  function reset() {
    setPreview(null)
    setError('')
    setSaved('')
  }

  function buildRequest(): JoinRequest {
    return {
      kind,
      leftKeys: keys.map((k) => k.left),
      rightKeys: keys.map((k) => k.right),
      caseSensitive,
      trimKeys,
      rightColumns: kind === 'anti_left' ? [] : rightCols,
      suffixB: suffixB || '_B',
      format,
      bom,
    }
  }

  async function runPreview() {
    if (!otherDoc || busy) return
    reset()
    setBusy('preview')
    setWork(0)
    try {
      const res = await request<JoinPreview>('join_preview', {
        id: doc.id,
        other: otherDoc.id,
        options: buildRequest(),
      })
      setPreview(res)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function runExport() {
    if (!otherDoc || busy) return
    setError('')
    setSaved('')
    setBusy('export')
    setWork(0)
    try {
      const res = await invoke<{ path: string; result: JoinResult } | null>('export_join', {
        id: doc.id,
        other: otherDoc.id,
        options: buildRequest(),
      })
      if (!res) return
      setSaved(
        `Guardadas ${n(res.result.outputRows)} filas en ${res.path} (${n(res.result.matchedRows)} con coincidencia).`,
      )
      if (openAfter) {
        onOpenResult(res.path)
        close()
      }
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
    if (canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      setError(String(e))
      setCanceling(false)
    })
  }

  return (
    <Dialog
      wide
      title={'Combinar (JOIN) desde «' + doc.info.name + '»'}
      icon={<GitMerge />}
      close={cancelOrClose}
    >
      <div className="modalcontent formstack diffbody">
        {!otherDoc ? (
          <>
            <div className="hint">
              Abre un segundo archivo para combinarlo con «{doc.info.name}».
            </div>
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
            <div className="readoptions joinoptions">
              <label>
                Unir con
                <select
                  aria-label="Unir con"
                  disabled={!!busy}
                  value={String(otherDoc.id)}
                  onChange={(e) => {
                    const nextId = Number(e.target.value)
                    const nextDoc = others.find((d) => d.id === nextId)
                    setOtherId(nextId)
                    const pair = autoKeyPair(doc, nextDoc)
                    setKeys([pair])
                    setRightCols(defaultRightSelection(nextDoc, [pair.right]))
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
                Tipo de JOIN
                <select
                  aria-label="Tipo de JOIN"
                  disabled={!!busy}
                  value={kind}
                  onChange={(e) => {
                    setKind(e.target.value as JoinKind)
                    reset()
                  }}
                >
                  <option value="inner">INNER — solo coincidencias</option>
                  <option value="left">LEFT — todas las de A</option>
                  <option value="right">RIGHT — todas las de B</option>
                  <option value="full">FULL — todas de A y B</option>
                  <option value="anti_left">Anti-JOIN — solo en A sin coincidencia</option>
                </select>
              </label>
            </div>

            <div className="joinkeys">
              <div className="sidehead">Columnas clave (A ↔ B)</div>
              {keys.map((pair, idx) => (
                <div className="joinkeyrow" key={idx}>
                  <select
                    aria-label={'Clave A ' + (idx + 1)}
                    disabled={!!busy}
                    value={pair.left}
                    onChange={(e) => {
                      const next = [...keys]
                      next[idx] = { ...next[idx], left: Number(e.target.value) }
                      setKeys(next)
                      reset()
                    }}
                  >
                    {doc.info.columns.map((c, ci) => (
                      <option key={ci} value={ci}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                  <span>↔</span>
                  <select
                    aria-label={'Clave B ' + (idx + 1)}
                    disabled={!!busy}
                    value={pair.right}
                    onChange={(e) => {
                      const next = [...keys]
                      next[idx] = { ...next[idx], right: Number(e.target.value) }
                      setKeys(next)
                      reset()
                    }}
                  >
                    {otherDoc.info.columns.map((c, ci) => (
                      <option key={ci} value={ci}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                  {keys.length > 1 && (
                    <button
                      type="button"
                      className="icon"
                      aria-label="Quitar par de clave"
                      disabled={!!busy}
                      onClick={() => {
                        setKeys(keys.filter((_, i) => i !== idx))
                        reset()
                      }}
                    >
                      <Trash2 />
                    </button>
                  )}
                </div>
              ))}
              <button
                type="button"
                className="link"
                disabled={!!busy}
                onClick={() => {
                  setKeys([...keys, { left: 0, right: 0 }])
                  reset()
                }}
              >
                <Plus />
                Añadir clave
              </button>
            </div>

            <div className="replacechecks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={caseSensitive}
                  disabled={!!busy}
                  onChange={(e) => {
                    setCaseSensitive(e.target.checked)
                    reset()
                  }}
                />
                Distinguir mayúsculas
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={trimKeys}
                  disabled={!!busy}
                  onChange={(e) => {
                    setTrimKeys(e.target.checked)
                    reset()
                  }}
                />
                Recortar espacios en claves
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={openAfter}
                  disabled={!!busy}
                  onChange={(e) => setOpenAfter(e.target.checked)}
                />
                Abrir resultado en una pestaña nueva
              </label>
            </div>

            <details className="advancedpanel">
              <summary>
                Opciones de salida · {kind === 'anti_left' ? '0' : rightCols.length} columnas de B ·{' '}
                {format.toUpperCase()}
              </summary>
              <fieldset disabled={!!busy} className="advancedsettings">
                <div className="readoptions">
                  <label>
                    Sufijo en columnas repetidas
                    <input
                      value={suffixB}
                      onChange={(e) => {
                        setSuffixB(e.target.value)
                        reset()
                      }}
                    />
                  </label>
                  <label>
                    Formato
                    <select
                      aria-label="Formato de salida"
                      value={format}
                      onChange={(e) => {
                        setFormat(e.target.value as 'csv' | 'tsv')
                        reset()
                      }}
                    >
                      <option value="csv">CSV (coma)</option>
                      <option value="tsv">TSV (tabulador)</option>
                    </select>
                  </label>
                </div>
                <label className="check">
                  <input type="checkbox" checked={bom} onChange={(e) => setBom(e.target.checked)} />
                  Añadir BOM UTF-8 (para Excel en Windows)
                </label>
                {kind !== 'anti_left' && (
                  <div className="colchecklist">
                    <div className="sidehead">Columnas a incluir de «{otherDoc.info.name}»</div>
                    <div className="colcheckgrid">
                      {otherDoc.info.columns.map((c, ci) => (
                        <label className="check" key={ci}>
                          <input
                            type="checkbox"
                            checked={rightCols.includes(ci)}
                            onChange={(e) => {
                              setRightCols(
                                e.target.checked
                                  ? [...rightCols, ci].sort((x, y) => x - y)
                                  : rightCols.filter((x) => x !== ci),
                              )
                              reset()
                            }}
                          />
                          <span>{c.name}</span>
                        </label>
                      ))}
                    </div>
                  </div>
                )}
              </fieldset>
            </details>

            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runPreview()}>
                {busy === 'preview' ? 'Calculando…' : 'Vista previa'}
              </button>
              <button type="button" className="btn primary" disabled={!!busy} onClick={() => void runExport()}>
                {busy === 'export' ? 'Guardando…' : 'Guardar JOIN…'}
              </button>
            </div>

            {busy && (
              <div className="diffprogress" role="status">
                <progress aria-label="Progreso" />
                {canceling ? 'Cancelando…' : busy === 'export' ? 'Combinando y guardando…' : 'Calculando vista previa…'}
                {work > 0 && ' ' + n(work) + ' filas'}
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

            {preview && (
              <>
                <div className="statsgrid">
                  {(
                    [
                      ['Salida', preview.outputRows],
                      ['Coincidencias A', preview.matchedRows],
                      ['Sin coinc. A', preview.unmatchedA],
                      ['Sin coinc. B', preview.unmatchedB],
                    ] as const
                  ).map(([label, value]) => (
                    <div className="statcard" key={label}>
                      <span>{label}</span>
                      <b>
                        {n(value)}
                        {label === 'Salida' && preview.countsEstimated ? '+' : ''}
                      </b>
                    </div>
                  ))}
                </div>
                {preview.manyToManyKeys > 0 && (
                  <div className="readwarning" role="status">
                    <AlertTriangle />
                    Hay {n(preview.manyToManyKeys)} claves repetidas en ambos archivos (relación N:M).
                  </div>
                )}
                {preview.rows.length > 0 && (
                  <div className="grouptablewrap">
                    <table className="grouptable previewtable">
                      <thead>
                        <tr>
                          {preview.columns.map((c, i) => (
                            <th key={i}>{c}</th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {preview.rows.map((row, ri) => (
                          <tr key={ri}>
                            {row.map((cell, ci) => (
                              <td key={ci}>{cell || '∅'}</td>
                            ))}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </>
            )}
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

export function ConcatDialog({
  docs,
  onPickOther,
  onOpenResult,
  close,
}: {
  docs: Doc[]
  onPickOther: () => void
  onOpenResult: (path: string) => void
  close: () => void
}) {
  const [order, setOrder] = useState<number[]>(() => docs.map((d) => d.id))
  const [enabled, setEnabled] = useState<number[]>(() => docs.map((d) => d.id))
  const [mode, setMode] = useState<ConcatMode>('union')
  const [caseSensitive, setCaseSensitive] = useState(false)
  const [sourceColumn, setSourceColumn] = useState('')
  const [deduplicate, setDeduplicate] = useState(false)
  const [filteredOnly, setFilteredOnly] = useState(false)
  const [format, setFormat] = useState<'csv' | 'tsv'>('csv')
  const [bom, setBom] = useState(false)
  const [openAfter, setOpenAfter] = useState(true)
  const [preview, setPreview] = useState<ConcatPreview | null>(null)
  const [busy, setBusy] = useState<'preview' | 'export' | null>(null)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState('')

  function cancelOrClose() {
    if (!busy) {
      close()
      return
    }
    if (canceling || selectedIds.length === 0) return
    setCanceling(true)
    void request('cancel', { id: selectedIds[0] }).catch((e) => {
      setError(String(e))
      setCanceling(false)
    })
  }

  const orderedDocs = order
    .map((id) => docs.find((d) => d.id === id))
    .filter((d): d is Doc => !!d)
  const selectedIds = order.filter((id) => enabled.includes(id) && docs.some((d) => d.id === id))

  function reset() {
    setPreview(null)
    setError('')
    setSaved('')
  }

  function move(idx: number, delta: -1 | 1) {
    const shown = orderedDocs
    const target = idx + delta
    if (target < 0 || target >= shown.length) return
    const idA = shown[idx].id
    const idB = shown[target].id
    const next = [...order]
    const posA = next.indexOf(idA)
    const posB = next.indexOf(idB)
    if (posA < 0 || posB < 0) return
    ;[next[posA], next[posB]] = [next[posB], next[posA]]
    setOrder(next)
    reset()
  }

  function buildRequest(): ConcatRequest {
    return {
      mode,
      caseSensitive,
      sourceColumn: sourceColumn.trim() || null,
      deduplicate,
      filteredOnly,
      format,
      bom,
    }
  }

  async function runPreview() {
    if (selectedIds.length < 2 || busy) return
    reset()
    setBusy('preview')
    try {
      const res = await request<ConcatPreview>('concat_preview', {
        ids: selectedIds,
        options: buildRequest(),
      })
      setPreview(res)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function runExport() {
    if (selectedIds.length < 2 || busy) return
    setError('')
    setSaved('')
    setBusy('export')
    try {
      const res = await invoke<{ path: string; result: ConcatResult } | null>('export_concat', {
        ids: selectedIds,
        options: buildRequest(),
      })
      if (!res) return
      setSaved(
        `Guardadas ${n(res.result.outputRows)} filas en ${res.path}` +
          (res.result.duplicatesRemoved > 0
            ? ` (${n(res.result.duplicatesRemoved)} duplicados omitidos).`
            : '.'),
      )
      if (openAfter) {
        onOpenResult(res.path)
        close()
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  return (
    <Dialog wide title="Unir archivos (apilar filas)" icon={<Combine />} close={cancelOrClose}>
      <div className="modalcontent formstack diffbody">
        {docs.length < 2 ? (
          <>
            <div className="hint">Abre al menos dos archivos para apilar sus filas.</div>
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
            <div className="concatlist">
              <div className="sidehead">Orden de archivos ({selectedIds.length} seleccionados)</div>
              {orderedDocs.map((d, idx) => (
                <div className="concatitem" key={d.id}>
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={enabled.includes(d.id)}
                      disabled={!!busy}
                      onChange={(e) => {
                        setEnabled(
                          e.target.checked
                            ? [...enabled, d.id]
                            : enabled.filter((id) => id !== d.id),
                        )
                        reset()
                      }}
                    />
                    <span>{d.info.name}</span>
                    <small>{n(d.info.status.total)} filas</small>
                  </label>
                  <div className="concatmove">
                    <button
                      type="button"
                      className="icon"
                      aria-label={'Subir ' + d.info.name}
                      disabled={!!busy || idx === 0}
                      onClick={() => move(idx, -1)}
                    >
                      <ArrowUp />
                    </button>
                    <button
                      type="button"
                      className="icon"
                      aria-label={'Bajar ' + d.info.name}
                      disabled={!!busy || idx === orderedDocs.length - 1}
                      onClick={() => move(idx, 1)}
                    >
                      <ArrowDown />
                    </button>
                  </div>
                </div>
              ))}
            </div>

            <div className="readoptions joinoptions">
              <label>
                Modo de columnas
                <select
                  aria-label="Modo de columnas"
                  disabled={!!busy}
                  value={mode}
                  onChange={(e) => {
                    setMode(e.target.value as ConcatMode)
                    reset()
                  }}
                >
                  <option value="union">Unión (todas las columnas)</option>
                  <option value="intersection">Intersección (solo columnas comunes)</option>
                  <option value="positional">Por posición</option>
                </select>
              </label>
              <label>
                Columna de archivo origen (opcional)
                <input
                  aria-label="Columna de archivo origen"
                  placeholder="p. ej. _origen"
                  disabled={!!busy}
                  value={sourceColumn}
                  onChange={(e) => {
                    setSourceColumn(e.target.value)
                    reset()
                  }}
                />
              </label>
            </div>

            <div className="replacechecks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={caseSensitive}
                  disabled={!!busy}
                  onChange={(e) => {
                    setCaseSensitive(e.target.checked)
                    reset()
                  }}
                />
                Distinguir mayúsculas en cabeceras
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={deduplicate}
                  disabled={!!busy}
                  onChange={(e) => {
                    setDeduplicate(e.target.checked)
                    reset()
                  }}
                />
                Eliminar filas duplicadas exactas
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={filteredOnly}
                  disabled={!!busy}
                  onChange={(e) => {
                    setFilteredOnly(e.target.checked)
                    reset()
                  }}
                />
                Solo filas visibles (filtradas)
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={openAfter}
                  disabled={!!busy}
                  onChange={(e) => setOpenAfter(e.target.checked)}
                />
                Abrir resultado en una pestaña nueva
              </label>
            </div>

            <div className="readoptions joinoptions">
              <label>
                Formato
                <select
                  aria-label="Formato de unión"
                  disabled={!!busy}
                  value={format}
                  onChange={(e) => {
                    setFormat(e.target.value as 'csv' | 'tsv')
                    reset()
                  }}
                >
                  <option value="csv">CSV (coma)</option>
                  <option value="tsv">TSV (tabulador)</option>
                </select>
              </label>
              <label className="check" style={{ alignSelf: 'end', paddingBottom: 6 }}>
                <input
                  type="checkbox"
                  checked={bom}
                  disabled={!!busy}
                  onChange={(e) => setBom(e.target.checked)}
                />
                Añadir BOM UTF-8
              </label>
            </div>

            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn"
                disabled={!!busy || selectedIds.length < 2}
                onClick={() => void runPreview()}
              >
                {busy === 'preview' ? 'Calculando…' : 'Vista previa'}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy || selectedIds.length < 2}
                onClick={() => void runExport()}
              >
                {busy === 'export' ? 'Guardando…' : 'Guardar unión…'}
              </button>
            </div>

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

            {preview && (
              <>
                <div className="statsgrid">
                  <div className="statcard">
                    <span>Filas de entrada</span>
                    <b>{n(preview.totalInputRows)}</b>
                  </div>
                  <div className="statcard">
                    <span>Filas de salida</span>
                    <b>{n(preview.outputRows)}</b>
                  </div>
                  <div className="statcard">
                    <span>Columnas</span>
                    <b>{n(preview.columns.length)}</b>
                  </div>
                  <div className="statcard">
                    <span>Duplicados omitidos</span>
                    <b>{n(preview.duplicatesRemoved)}</b>
                  </div>
                </div>
                {preview.omittedColumns.length > 0 && (
                  <div className="readwarning" role="status">
                    <AlertTriangle />
                    Columnas omitidas ({preview.omittedColumns.length}):{' '}
                    {preview.omittedColumns.join(', ')}.
                  </div>
                )}
                {preview.rows.length > 0 && (
                  <div className="grouptablewrap">
                    <table className="grouptable previewtable">
                      <thead>
                        <tr>
                          {preview.columns.map((c, i) => (
                            <th key={i}>{c}</th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {preview.rows.map((row, ri) => (
                          <tr key={ri}>
                            {row.map((cell, ci) => (
                              <td key={ci}>{cell || '∅'}</td>
                            ))}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </>
            )}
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

export function SplitDialog({
  doc,
  hasView,
  close,
}: {
  doc: Doc
  hasView: boolean
  close: () => void
}) {
  const basePrefix = doc.info.name.replace(/\.gz$/i, '').replace(/\.[^.]*$/, '') || 'parte'
  const [mode, setMode] = useState<SplitMode>('by_rows')
  const [rowsPerFile, setRowsPerFile] = useState('10000')
  const [parts, setParts] = useState('2')
  const [column, setColumn] = useState(0)
  const [filtered, setFiltered] = useState(false)
  const [prefix, setPrefix] = useState(basePrefix)
  const [includeHeader, setIncludeHeader] = useState(!doc.info.format.noHeader)
  const [format, setFormat] = useState<'csv' | 'tsv'>('csv')
  const [bom, setBom] = useState(false)
  const [overwrite, setOverwrite] = useState(false)
  const [preview, setPreview] = useState<SplitPreview | null>(null)
  const [busy, setBusy] = useState<'preview' | 'export' | null>(null)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState('')

  function cancelOrClose() {
    if (!busy) {
      close()
      return
    }
    if (canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      setError(String(e))
      setCanceling(false)
    })
  }

  function reset() {
    setPreview(null)
    setError('')
    setSaved('')
  }

  function buildRequest(): SplitRequest {
    const r = Math.max(0, Math.trunc(Number(rowsPerFile) || 0))
    const p = Math.max(0, Math.trunc(Number(parts) || 0))
    return {
      mode,
      rowsPerFile: mode === 'by_rows' ? r : null,
      parts: mode === 'by_parts' ? p : null,
      column: mode === 'by_column' ? column : null,
      filtered: hasView && filtered,
      includeHeader,
      prefix,
      format,
      bom,
      overwrite,
    }
  }

  async function runPreview() {
    if (busy) return
    reset()
    setBusy('preview')
    try {
      const res = await request<SplitPreview>('split_preview', {
        id: doc.id,
        options: buildRequest(),
      })
      setPreview(res)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function runExport() {
    if (busy) return
    setError('')
    setSaved('')
    setBusy('export')
    try {
      const res = await invoke<{ directory: string; result: SplitResult } | null>('export_split', {
        id: doc.id,
        options: buildRequest(),
      })
      if (!res) return
      setSaved(
        `Creados ${n(res.result.filesCreated)} archivos (${n(res.result.totalRows)} filas) en ${res.directory}.`,
      )
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  return (
    <Dialog wide title={'Dividir «' + doc.info.name + '»'} icon={<Scissors />} close={cancelOrClose}>
      <div className="modalcontent formstack diffbody">
        <div className="readoptions joinoptions">
          <label>
            Criterio de división
            <select
              aria-label="Criterio de división"
              disabled={!!busy}
              value={mode}
              onChange={(e) => {
                setMode(e.target.value as SplitMode)
                reset()
              }}
            >
              <option value="by_rows">Por número de filas</option>
              <option value="by_parts">En N partes iguales</option>
              <option value="by_column">Por valor de columna</option>
            </select>
          </label>
          {mode === 'by_rows' && (
            <label>
              Filas por archivo
              <input
                aria-label="Filas por archivo"
                type="number"
                min={1}
                disabled={!!busy}
                value={rowsPerFile}
                onChange={(e) => {
                  setRowsPerFile(e.target.value)
                  reset()
                }}
              />
            </label>
          )}
          {mode === 'by_parts' && (
            <label>
              Número de partes
              <input
                aria-label="Número de partes"
                type="number"
                min={2}
                max={1000}
                disabled={!!busy}
                value={parts}
                onChange={(e) => {
                  setParts(e.target.value)
                  reset()
                }}
              />
            </label>
          )}
          {mode === 'by_column' && (
            <label>
              Columna
              <select
                aria-label="Columna para dividir"
                disabled={!!busy}
                value={column}
                onChange={(e) => {
                  setColumn(Number(e.target.value))
                  reset()
                }}
              >
                {doc.info.columns.map((c, ci) => (
                  <option key={ci} value={ci}>
                    {c.name}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>

        <div className="readoptions joinoptions">
          <label>
            Prefijo de los archivos
            <input
              aria-label="Prefijo de los archivos"
              disabled={!!busy}
              value={prefix}
              onChange={(e) => {
                setPrefix(e.target.value)
                reset()
              }}
            />
          </label>
          <label>
            Formato
            <select
              aria-label="Formato de división"
              disabled={!!busy}
              value={format}
              onChange={(e) => {
                setFormat(e.target.value as 'csv' | 'tsv')
                reset()
              }}
            >
              <option value="csv">CSV (coma)</option>
              <option value="tsv">TSV (tabulador)</option>
            </select>
          </label>
        </div>

        <div className="replacechecks">
          {hasView && (
            <label className="check">
              <input
                type="checkbox"
                checked={filtered}
                disabled={!!busy}
                onChange={(e) => {
                  setFiltered(e.target.checked)
                  reset()
                }}
              />
              Solo vista actual ({n(doc.info.status.count)} filas)
            </label>
          )}
          <label className="check">
            <input
              type="checkbox"
              checked={includeHeader}
              disabled={!!busy}
              onChange={(e) => {
                setIncludeHeader(e.target.checked)
                reset()
              }}
            />
            Incluir cabecera
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={bom}
              disabled={!!busy}
              onChange={(e) => setBom(e.target.checked)}
            />
            Añadir BOM UTF-8
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={overwrite}
              disabled={!!busy}
              onChange={(e) => setOverwrite(e.target.checked)}
            />
            Sobrescribir archivos existentes
          </label>
        </div>

        <div className="replacechecks diffactions">
          <button type="button" className="btn" disabled={!!busy} onClick={() => void runPreview()}>
            {busy === 'preview' ? 'Calculando…' : 'Vista previa'}
          </button>
          <button type="button" className="btn primary" disabled={!!busy} onClick={() => void runExport()}>
            {busy === 'export' ? 'Dividiendo…' : 'Elegir carpeta y dividir…'}
          </button>
        </div>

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

        {preview && (
          <>
            <div className="statsgrid">
              <div className="statcard">
                <span>Archivos a crear</span>
                <b>{n(preview.filesCreated)}</b>
              </div>
              <div className="statcard">
                <span>Filas totales</span>
                <b>{n(preview.totalRows)}</b>
              </div>
            </div>
            <div className="grouptablewrap">
              <table className="grouptable">
                <thead>
                  <tr>
                    <th>Archivo</th>
                    <th style={{ textAlign: 'right' }}>Filas</th>
                  </tr>
                </thead>
                <tbody>
                  {preview.files.map((f) => (
                    <tr key={f.name}>
                      <td>{f.name}</td>
                      <td style={{ textAlign: 'right' }}>{n(f.rows)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {preview.listTruncated && (
              <div className="hint">
                Mostrando los primeros {n(preview.files.length)} de {n(preview.filesCreated)}{' '}
                archivos.
              </div>
            )}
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
