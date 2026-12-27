import { useEffect, useState } from 'react'
import { AlertTriangle, Calculator } from 'lucide-react'
import { Dialog } from './controls'
import {
  integerInRange,
  type AdvancedTransform,
  type AdvancedTransformResult,
  type Doc,
  type FormulaResult,
  type Info,
  type Status,
  n,
  request,
} from './model'

type Tab = 'formula' | 'split' | 'merge' | 'fill' | 'regex'

const quickFuncs = [
  'IF(',
  'CONCAT(',
  'ROUND(',
  'UPPER(',
  'TRIM(',
  'DATE_DIFF(',
  'REGEX_EXTRACT(',
  'COALESCE(',
  'IFERROR(',
]

export function FormulaDialog({
  doc,
  hasView,
  onApplied,
  close,
}: {
  doc: Doc
  hasView: boolean
  onApplied: (info: Info, message: string) => void
  close: () => void
}) {
  const [tab, setTab] = useState<Tab>('formula')
  const [busy, setBusy] = useState<'preview' | 'apply' | null>(null)
  const [work, setWork] = useState(0)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')

  // Formula tab
  const [expression, setExpression] = useState('')
  const [destMode, setDestMode] = useState<'new' | 'existing'>('new')
  const [newColName, setNewColName] = useState('')
  const [targetCol, setTargetCol] = useState(0)
  const [filteredOnly, setFilteredOnly] = useState(false)
  const [formulaRes, setFormulaRes] = useState<FormulaResult | null>(null)

  // Split column tab
  const [splitCol, setSplitCol] = useState(0)
  const [splitDelim, setSplitDelim] = useState(' ')
  const [splitRegex, setSplitRegex] = useState(false)
  const [splitMax, setSplitMax] = useState('2')
  const [splitPrefix, setSplitPrefix] = useState('')
  const [splitTrim, setSplitTrim] = useState(true)
  const [splitKeep, setSplitKeep] = useState(true)

  // Merge columns tab
  const [mergeCols, setMergeCols] = useState<number[]>(() =>
    doc.info.columns.length >= 2 ? [0, 1] : [0],
  )
  const [mergeSep, setMergeSep] = useState(' ')
  const [mergeName, setMergeName] = useState('')
  const [mergeSkipEmpty, setMergeSkipEmpty] = useState(true)
  const [mergeRemove, setMergeRemove] = useState(false)

  // Fill blanks tab
  const [fillCol, setFillCol] = useState(0)
  const [fillMode, setFillMode] = useState<'down' | 'up' | 'constant'>('down')
  const [fillValue, setFillValue] = useState('')
  const [fillFiltered, setFillFiltered] = useState(false)

  // Regex extract tab
  const [rxCol, setRxCol] = useState(0)
  const [rxPattern, setRxPattern] = useState('')
  const [rxGroup, setRxGroup] = useState('0')
  const [rxName, setRxName] = useState('')
  const [rxFallback, setRxFallback] = useState('')

  const [advRes, setAdvRes] = useState<AdvancedTransformResult | null>(null)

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

  function clearResult() {
    setError('')
    setFormulaRes(null)
    setAdvRes(null)
  }

  function escapeColRef(name: string): string {
    return '[' + name.replaceAll('\\', '\\\\').replaceAll(']', '\\]') + ']'
  }

  async function runFormula(dryRun: boolean) {
    if (busy) return
    setError('')
    if (dryRun) setFormulaRes(null)
    setBusy(dryRun ? 'preview' : 'apply')
    setWork(0)
    try {
      const res = await request<FormulaResult>('formula', {
        id: doc.id,
        options: {
          expression,
          targetColumn: destMode === 'existing' ? targetCol : null,
          newColumnName: destMode === 'new' ? newColName : null,
          insertAt: null,
          filteredOnly: destMode === 'existing' && hasView && filteredOnly,
          dryRun,
        },
      })
      if (dryRun) {
        setFormulaRes(res)
      } else if (res.info) {
        const msg =
          res.columnsCreated.length > 0
            ? `Columna «${res.columnsCreated[0]}» creada (${n(res.cellsChanged)} celdas` +
              (res.errorCount > 0 ? `, ${n(res.errorCount)} errores)` : ').')
            : `Actualizadas ${n(res.cellsChanged)} celdas` +
              (res.errorCount > 0 ? ` (${n(res.errorCount)} errores).` : '.')
        onApplied(res.info, msg)
        close()
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  function buildAdvancedOp(): AdvancedTransform {
    if (tab === 'split') {
      return {
        kind: 'split_column',
        column: splitCol,
        delimiter: splitDelim,
        regex: splitRegex,
        maxParts: integerInRange(splitMax, 2, 20),
        prefix: splitPrefix,
        trimParts: splitTrim,
        keepOriginal: splitKeep,
      }
    }
    if (tab === 'merge') {
      return {
        kind: 'merge_columns',
        columns: mergeCols,
        separator: mergeSep,
        newName: mergeName,
        skipEmpty: mergeSkipEmpty,
        removeOriginals: mergeRemove,
      }
    }
    if (tab === 'fill') {
      return {
        kind: 'fill_blanks',
        column: fillCol,
        mode: fillMode,
        value: fillValue,
        filteredOnly: hasView && fillFiltered,
      }
    }
    return {
      kind: 'regex_extract',
      column: rxCol,
      pattern: rxPattern,
      group: integerInRange(rxGroup, 0),
      newName: rxName,
      fallback: rxFallback,
    }
  }

  async function runAdvanced(dryRun: boolean) {
    if (busy) return
    setError('')
    if (dryRun) setAdvRes(null)
    setBusy(dryRun ? 'preview' : 'apply')
    setWork(0)
    try {
      const res = await request<AdvancedTransformResult>('advanced_transform', {
        id: doc.id,
        options: {
          dryRun,
          op: buildAdvancedOp(),
        },
      })
      if (dryRun) {
        setAdvRes(res)
      } else if (res.info) {
        const msg =
          res.columnsCreated.length > 0
            ? `Creadas ${res.columnsCreated.length} columnas (${n(res.cellsChanged)} celdas).`
            : `Actualizadas ${n(res.cellsChanged)} celdas.`
        onApplied(res.info, msg)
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
      title={'Fórmulas y transformaciones — «' + doc.info.name + '»'}
      icon={<Calculator />}
      close={cancelOrClose}
    >
      <div className="modalcontent formstack diffbody">
        <div className="audittabs" role="tablist" aria-label="Transformaciones avanzadas">
          {(
            [
              ['formula', 'Fórmula'],
              ['split', 'Dividir columna'],
              ['merge', 'Combinar columnas'],
              ['fill', 'Rellenar huecos'],
              ['regex', 'Extraer regex'],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              className={'btn' + (tab === id ? ' on' : '')}
              disabled={!!busy}
              onClick={() => {
                setTab(id)
                clearResult()
              }}
            >
              {label}
            </button>
          ))}
        </div>

        {tab === 'formula' && (
          <>
            <label>
              Expresión
              <textarea
                aria-label="Expresión de fórmula"
                className="formulaeditor"
                rows={3}
                disabled={!!busy}
                placeholder='Ej.: IF([Importe] > 100, ROUND([Importe] * 1.21, 2), [Importe])'
                value={expression}
                onChange={(e) => {
                  setExpression(e.target.value)
                  clearResult()
                }}
              />
            </label>
            <div className="formulachips">
              {doc.info.columns.slice(0, 12).map((c, i) => (
                <button
                  key={i}
                  type="button"
                  className="chip"
                  disabled={!!busy}
                  onClick={() => {
                    setExpression((prev) => prev + escapeColRef(c.name))
                    clearResult()
                  }}
                >
                  [{c.name}]
                </button>
              ))}
            </div>
            <div className="formulachips">
              {quickFuncs.map((fn) => (
                <button
                  key={fn}
                  type="button"
                  className="chip"
                  disabled={!!busy}
                  onClick={() => {
                    setExpression((prev) => prev + fn)
                    clearResult()
                  }}
                >
                  {fn})
                </button>
              ))}
            </div>
            <div className="readoptions joinoptions">
              <label>
                Destino
                <select
                  aria-label="Destino de fórmula"
                  disabled={!!busy}
                  value={destMode}
                  onChange={(e) => {
                    setDestMode(e.target.value as 'new' | 'existing')
                    clearResult()
                  }}
                >
                  <option value="new">Nueva columna</option>
                  <option value="existing">Sobrescribir columna existente</option>
                </select>
              </label>
              {destMode === 'new' ? (
                <label>
                  Nombre de la nueva columna
                  <input
                    aria-label="Nombre de la nueva columna"
                    disabled={!!busy}
                    placeholder="p. ej. Total"
                    value={newColName}
                    onChange={(e) => {
                      setNewColName(e.target.value)
                      clearResult()
                    }}
                  />
                </label>
              ) : (
                <label>
                  Columna a sobrescribir
                  <select
                    aria-label="Columna a sobrescribir"
                    disabled={!!busy}
                    value={targetCol}
                    onChange={(e) => {
                      setTargetCol(Number(e.target.value))
                      clearResult()
                    }}
                  >
                    {doc.info.columns.map((c, i) => (
                      <option key={i} value={i}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </div>
            {destMode === 'existing' && hasView && (
              <label className="check">
                <input
                  type="checkbox"
                  checked={filteredOnly}
                  disabled={!!busy}
                  onChange={(e) => {
                    setFilteredOnly(e.target.checked)
                    clearResult()
                  }}
                />
                Solo vista actual ({n(doc.info.status.count)} filas)
              </label>
            )}
            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runFormula(true)}>
                {busy === 'preview' ? 'Calculando…' : 'Vista previa'}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runFormula(false)}
              >
                {busy === 'apply' ? 'Aplicando…' : 'Aplicar fórmula'}
              </button>
            </div>
          </>
        )}

        {tab === 'split' && (
          <>
            <div className="readoptions joinoptions">
              <label>
                Columna a dividir
                <select
                  aria-label="Columna a dividir"
                  disabled={!!busy}
                  value={splitCol}
                  onChange={(e) => {
                    setSplitCol(Number(e.target.value))
                    clearResult()
                  }}
                >
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Separador
                <input
                  aria-label="Separador de columna"
                  disabled={!!busy}
                  value={splitDelim}
                  onChange={(e) => {
                    setSplitDelim(e.target.value)
                    clearResult()
                  }}
                />
              </label>
              <label>
                Máximo de partes (2–20)
                <input
                  aria-label="Máximo de partes"
                  type="number"
                  min={2}
                  max={20}
                  disabled={!!busy}
                  value={splitMax}
                  onBlur={() => setSplitMax(String(integerInRange(splitMax, 2, 20)))}
                  onChange={(e) => {
                    setSplitMax(e.target.value)
                    clearResult()
                  }}
                />
              </label>
              <label>
                Prefijo (opcional)
                <input
                  aria-label="Prefijo de columnas"
                  placeholder={doc.info.columns[splitCol]?.name}
                  disabled={!!busy}
                  value={splitPrefix}
                  onChange={(e) => {
                    setSplitPrefix(e.target.value)
                    clearResult()
                  }}
                />
              </label>
            </div>
            <div className="replacechecks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={splitRegex}
                  disabled={!!busy}
                  onChange={(e) => {
                    setSplitRegex(e.target.checked)
                    clearResult()
                  }}
                />
                Usar regex
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={splitTrim}
                  disabled={!!busy}
                  onChange={(e) => {
                    setSplitTrim(e.target.checked)
                    clearResult()
                  }}
                />
                Recortar espacios
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={splitKeep}
                  disabled={!!busy}
                  onChange={(e) => {
                    setSplitKeep(e.target.checked)
                    clearResult()
                  }}
                />
                Conservar columna original
              </label>
            </div>
            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runAdvanced(true)}>
                Vista previa
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runAdvanced(false)}
              >
                Dividir columna
              </button>
            </div>
          </>
        )}

        {tab === 'merge' && (
          <>
            <div className="colchecklist">
              <div className="sidehead">Columnas a combinar (en orden de selección)</div>
              <div className="colcheckgrid">
                {doc.info.columns.map((c, i) => (
                  <label className="check" key={i}>
                    <input
                      type="checkbox"
                      checked={mergeCols.includes(i)}
                      disabled={!!busy}
                      onChange={(e) => {
                        setMergeCols(
                          e.target.checked ? [...mergeCols, i] : mergeCols.filter((x) => x !== i),
                        )
                        clearResult()
                      }}
                    />
                    <span>{c.name}</span>
                  </label>
                ))}
              </div>
            </div>
            <div className="readoptions joinoptions">
              <label>
                Nombre de la nueva columna
                <input
                  aria-label="Nombre de columna combinada"
                  placeholder="p. ej. Completo"
                  disabled={!!busy}
                  value={mergeName}
                  onChange={(e) => {
                    setMergeName(e.target.value)
                    clearResult()
                  }}
                />
              </label>
              <label>
                Separador
                <input
                  aria-label="Separador al combinar"
                  disabled={!!busy}
                  value={mergeSep}
                  onChange={(e) => {
                    setMergeSep(e.target.value)
                    clearResult()
                  }}
                />
              </label>
            </div>
            <div className="replacechecks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={mergeSkipEmpty}
                  disabled={!!busy}
                  onChange={(e) => {
                    setMergeSkipEmpty(e.target.checked)
                    clearResult()
                  }}
                />
                Omitir valores vacíos
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={mergeRemove}
                  disabled={!!busy}
                  onChange={(e) => {
                    setMergeRemove(e.target.checked)
                    clearResult()
                  }}
                />
                Eliminar columnas originales
              </label>
            </div>
            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runAdvanced(true)}>
                Vista previa
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runAdvanced(false)}
              >
                Combinar columnas
              </button>
            </div>
          </>
        )}

        {tab === 'fill' && (
          <>
            <div className="readoptions joinoptions">
              <label>
                Columna
                <select
                  aria-label="Columna a rellenar"
                  disabled={!!busy}
                  value={fillCol}
                  onChange={(e) => {
                    setFillCol(Number(e.target.value))
                    clearResult()
                  }}
                >
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Modo de relleno
                <select
                  aria-label="Modo de relleno"
                  disabled={!!busy}
                  value={fillMode}
                  onChange={(e) => {
                    setFillMode(e.target.value as 'down' | 'up' | 'constant')
                    clearResult()
                  }}
                >
                  <option value="down">Hacia abajo (copiar valor anterior)</option>
                  <option value="up">Hacia arriba (copiar valor siguiente)</option>
                  <option value="constant">Valor fijo</option>
                </select>
              </label>
            </div>
            {fillMode === 'constant' && (
              <label>
                Valor fijo
                <input
                  aria-label="Valor fijo"
                  disabled={!!busy}
                  value={fillValue}
                  onChange={(e) => {
                    setFillValue(e.target.value)
                    clearResult()
                  }}
                />
              </label>
            )}
            {hasView && (
              <label className="check">
                <input
                  type="checkbox"
                  checked={fillFiltered}
                  disabled={!!busy}
                  onChange={(e) => {
                    setFillFiltered(e.target.checked)
                    clearResult()
                  }}
                />
                Solo vista actual ({n(doc.info.status.count)} filas)
              </label>
            )}
            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runAdvanced(true)}>
                Vista previa
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runAdvanced(false)}
              >
                Rellenar huecos
              </button>
            </div>
          </>
        )}

        {tab === 'regex' && (
          <>
            <div className="readoptions joinoptions">
              <label>
                Columna origen
                <select
                  aria-label="Columna origen regex"
                  disabled={!!busy}
                  value={rxCol}
                  onChange={(e) => {
                    setRxCol(Number(e.target.value))
                    clearResult()
                  }}
                >
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Nombre de nueva columna
                <input
                  aria-label="Nombre columna extraída"
                  placeholder="p. ej. Codigo"
                  disabled={!!busy}
                  value={rxName}
                  onChange={(e) => {
                    setRxName(e.target.value)
                    clearResult()
                  }}
                />
              </label>
              <label>
                Patrón regex
                <input
                  aria-label="Patrón regex"
                  placeholder="p. ej. PED-(\d+)"
                  disabled={!!busy}
                  value={rxPattern}
                  onChange={(e) => {
                    setRxPattern(e.target.value)
                    clearResult()
                  }}
                />
              </label>
              <label>
                Grupo de captura (0 = todo)
                <input
                  aria-label="Grupo de captura"
                  type="number"
                  min={0}
                  disabled={!!busy}
                  value={rxGroup}
                  onBlur={() => setRxGroup(String(integerInRange(rxGroup, 0)))}
                  onChange={(e) => {
                    setRxGroup(e.target.value)
                    clearResult()
                  }}
                />
              </label>
            </div>
            <label>
              Valor si no coincide (opcional)
              <input
                aria-label="Valor si no coincide"
                disabled={!!busy}
                value={rxFallback}
                onChange={(e) => {
                  setRxFallback(e.target.value)
                  clearResult()
                }}
              />
            </label>
            <div className="replacechecks diffactions">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void runAdvanced(true)}>
                Vista previa
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runAdvanced(false)}
              >
                Extraer columna
              </button>
            </div>
          </>
        )}

        {busy && (
          <div className="diffprogress" role="status">
            <progress aria-label="Progreso" />
            {canceling ? 'Cancelando…' : busy === 'apply' ? 'Aplicando…' : 'Calculando vista previa…'}
            {work > 0 && ' ' + n(work) + ' filas'}
          </div>
        )}
        {error && (
          <div role="alert" className="validation">
            {error}
          </div>
        )}

        {formulaRes && (
          <>
            <div className="statsgrid">
              <div className="statcard">
                <span>Filas afectadas</span>
                <b>{n(formulaRes.affectedRows)}</b>
              </div>
              <div className="statcard">
                <span>Celdas modificadas</span>
                <b>{n(formulaRes.cellsChanged)}</b>
              </div>
              <div className="statcard">
                <span>Errores</span>
                <b>{n(formulaRes.errorCount)}</b>
              </div>
            </div>
            {formulaRes.capped && (
              <div className="readwarning" role="status">
                <AlertTriangle />
                Se supera el límite de 200.000 celdas modificadas en memoria.
              </div>
            )}
            {formulaRes.errorCount > 0 && (
              <div className="readwarning" role="status">
                <AlertTriangle />
                {n(formulaRes.errorCount)} filas devolvieron error (ej.: fila{' '}
                {formulaRes.sampleErrors[0]?.row}: {formulaRes.sampleErrors[0]?.message}). Usa
                IFERROR() para sustituirlos.
              </div>
            )}
            {formulaRes.preview.length > 0 && (
              <div className="grouptablewrap">
                <table className="grouptable previewtable">
                  <thead>
                    <tr>
                      <th>Fila</th>
                      <th>Resultado</th>
                    </tr>
                  </thead>
                  <tbody>
                    {formulaRes.preview.map((row) => (
                      <tr key={row.row}>
                        <td>{n(row.row)}</td>
                        <td title={row.error ?? undefined}>{row.value || '∅'}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}

        {advRes && (
          <>
            <div className="statsgrid">
              <div className="statcard">
                <span>Filas afectadas</span>
                <b>{n(advRes.affectedRows)}</b>
              </div>
              <div className="statcard">
                <span>Celdas con valor</span>
                <b>{n(advRes.cellsChanged)}</b>
              </div>
              {advRes.overflowRows > 0 && (
                <div className="statcard">
                  <span>Con resto agrupado</span>
                  <b>{n(advRes.overflowRows)}</b>
                </div>
              )}
            </div>
            {advRes.capped && (
              <div className="readwarning" role="status">
                <AlertTriangle />
                Se supera el límite de 200.000 celdas modificadas en memoria.
              </div>
            )}
            {advRes.overflowRows > 0 && (
              <div className="hint">
                En {n(advRes.overflowRows)} filas había más partes que el máximo elegido; el resto se
                conserva íntegro en la última columna.
              </div>
            )}
            {advRes.previewRows.length > 0 && (
              <div className="grouptablewrap">
                <table className="grouptable previewtable">
                  <thead>
                    <tr>
                      {advRes.previewColumns.map((c, i) => (
                        <th key={i}>{c}</th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {advRes.previewRows.map((row, ri) => (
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
      </div>
      <footer>
        <button className="btn" disabled={canceling} onClick={cancelOrClose}>
          {busy ? 'Cancelar' : 'Cerrar'}
        </button>
      </footer>
    </Dialog>
  )
}
