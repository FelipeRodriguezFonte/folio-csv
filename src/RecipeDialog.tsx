import { useId, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowDown, ArrowUp, Plus, Trash2, Workflow } from 'lucide-react'
import { Dialog } from './controls'
import {
  integerInRange,
  type BatchOptions,
  type BatchRunResult,
  type Doc,
  type Info,
  type Recipe,
  type RecipeRunResult,
  type RecipeStep,
  type TransformOp,
  n,
  persist,
  persisted,
  request,
} from './model'

type Tab = 'editor' | 'batch'
type StepKind = RecipeStep['kind']

const stepLabels: Record<StepKind, string> = {
  transform_column: 'Transformar columna',
  replace: 'Buscar y reemplazar',
  deduplicate: 'Eliminar duplicados',
  formula: 'Fórmula',
  split_column: 'Dividir columna',
  merge_columns: 'Combinar columnas',
  fill_blanks: 'Rellenar huecos',
  regex_extract: 'Extraer regex',
  filter_keep: 'Conservar filas (filtro)',
  add_column: 'Añadir columna',
  remove_column: 'Eliminar columna',
}

function makeDefaultStep(kind: StepKind, firstCol: string, secondCol: string): RecipeStep {
  switch (kind) {
    case 'transform_column':
      return { kind, column: firstCol, op: 'trim' }
    case 'replace':
      return { kind, column: null, find: '', replace: '', caseSensitive: false, regex: false }
    case 'deduplicate':
      return { kind, columns: firstCol ? [firstCol] : [], caseSensitive: true }
    case 'formula':
      return { kind, expression: '', targetColumn: null, newColumnName: 'Resultado' }
    case 'split_column':
      return {
        kind,
        column: firstCol,
        delimiter: ' ',
        regex: false,
        maxParts: 2,
        prefix: '',
        trimParts: true,
        keepOriginal: true,
      }
    case 'merge_columns':
      return {
        kind,
        columns: [firstCol, secondCol].filter(Boolean),
        separator: ' ',
        newName: 'Combinada',
        skipEmpty: true,
        removeOriginals: false,
      }
    case 'fill_blanks':
      return { kind, column: firstCol, mode: 'down', value: '' }
    case 'regex_extract':
      return { kind, column: firstCol, pattern: '', group: 0, newName: 'Extraida', fallback: '' }
    case 'filter_keep':
      return { kind, column: firstCol, op: 'notEmpty', value: '', value2: '', caseSensitive: false }
    case 'add_column':
      return { kind, name: 'Nueva', initial: '' }
    case 'remove_column':
      return { kind, column: firstCol }
  }
}

// Keep commas and whitespace while typing. A different step or recipe supplies
// a different array, so it immediately replaces the local draft.
function ColumnList({
  columns,
  placeholder,
  onChange,
}: {
  columns: string[]
  placeholder: string
  onChange: (columns: string[]) => void
}) {
  const [draft, setDraft] = useState<{ columns: string[]; text: string }>()
  return (
    <input
      placeholder={placeholder}
      value={draft?.columns === columns ? draft.text : columns.join(', ')}
      onChange={(e) => {
        const text = e.target.value
        const next = text
          .split(',')
          .map((name) => name.trim())
          .filter(Boolean)
        setDraft({ columns: next, text })
        onChange(next)
      }}
    />
  )
}

function SplitLimit({
  index,
  step,
  update,
}: {
  index: number
  step: Extract<RecipeStep, { kind: 'split_column' }>
  update: (step: RecipeStep) => void
}) {
  const [draft, setDraft] = useState<{ step: RecipeStep; text: string }>()
  return (
    <input
      type="number"
      min={2}
      max={20}
      aria-label={'Máximo de partes paso ' + (index + 1)}
      value={draft?.step === step ? draft.text : step.maxParts}
      onChange={(e) => {
        const text = e.target.value
        const next = { ...step, maxParts: integerInRange(text, 2, 20) }
        setDraft({ step: next, text })
        update(next)
      }}
      onBlur={() => setDraft(undefined)}
    />
  )
}

export function RecipeDialog({
  doc,
  docs,
  onApplied,
  close,
}: {
  doc: Doc
  docs: Doc[]
  onApplied: (info: Info, message: string) => void
  close: () => void
}) {
  const colListId = useId()
  const firstCol = doc.info.columns[0]?.name ?? ''
  const secondCol = doc.info.columns[1]?.name ?? firstCol
  const [tab, setTab] = useState<Tab>('editor')
  const [library, setLibrary] = useState<Recipe[]>(() => persisted<Recipe[]>('recetas', []))
  const [name, setName] = useState('')
  const [steps, setSteps] = useState<RecipeStep[]>([])
  const [newKind, setNewKind] = useState<StepKind>('transform_column')
  const [runRes, setRunRes] = useState<RecipeRunResult | null>(null)

  const [batchPaths, setBatchPaths] = useState<string[]>([])
  const [batchFormat, setBatchFormat] = useState<BatchOptions['format']>('csv')
  const [batchSuffix, setBatchSuffix] = useState('_procesado')
  const [batchBom, setBatchBom] = useState(false)
  const [batchOverwrite, setBatchOverwrite] = useState(false)
  const [batchRes, setBatchRes] = useState<BatchRunResult | null>(null)

  const [busy, setBusy] = useState<'validate' | 'run' | 'batch' | 'io' | null>(null)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [message, setMessage] = useState('')

  const currentRecipe = (): Recipe => ({
    version: 1,
    name: name.trim() || 'Receta',
    description: '',
    steps,
  })

  function saveLocal(remove = false) {
    const label = name.trim()
    if (!label) return
    const next = library.filter((r) => r.name !== label)
    if (!remove) next.push({ version: 1, name: label, description: '', steps })
    persist('recetas', next)
    setLibrary(next)
    setMessage(remove ? 'Receta eliminada.' : 'Receta guardada en este equipo.')
    if (remove) setName('')
  }

  function updateStep(idx: number, next: RecipeStep) {
    setSteps((prev) => prev.map((s, i) => (i === idx ? next : s)))
    setRunRes(null)
    setError('')
  }

  function moveStep(idx: number, delta: -1 | 1) {
    const target = idx + delta
    if (target < 0 || target >= steps.length) return
    const next = [...steps]
    ;[next[idx], next[target]] = [next[target], next[idx]]
    setSteps(next)
    setRunRes(null)
  }

  async function importJson() {
    if (busy) return
    setError('')
    setMessage('')
    setBusy('io')
    try {
      const loaded = await invoke<Recipe | null>('load_recipe_file')
      if (loaded) {
        setName(loaded.name)
        setSteps(loaded.steps)
        setRunRes(null)
        setMessage(`Receta «${loaded.name}» importada (${loaded.steps.length} pasos).`)
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
    }
  }

  async function exportJson() {
    if (busy) return
    setError('')
    setMessage('')
    setBusy('io')
    try {
      const path = await invoke<string | null>('save_recipe_file', { recipe: currentRecipe() })
      if (path) setMessage('Receta exportada a ' + path)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
    }
  }

  async function validateOrRun(run: boolean) {
    if (busy) return
    setError('')
    setMessage('')
    setRunRes(null)
    setBusy(run ? 'run' : 'validate')
    try {
      const action = run ? 'run_recipe' : 'validate_recipe'
      const res = await request<RecipeRunResult>(action, { id: doc.id, recipe: currentRecipe() })
      setRunRes(res)
      if (run && res.info) {
        onApplied(res.info, `Receta aplicada (${res.steps.length} pasos).`)
      } else {
        setMessage(`Receta válida (${res.steps.length} pasos).`)
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function pickBatchFiles() {
    if (busy) return
    setError('')
    try {
      const picked = await invoke<string[]>('pick', { preview: false })
      if (picked.length) {
        setBatchPaths((prev) => Array.from(new Set([...prev, ...picked])))
        setBatchRes(null)
      }
    } catch (e) {
      setError(String(e))
    }
  }

  async function executeBatch() {
    if (busy || !batchPaths.length) return
    setError('')
    setMessage('')
    setBatchRes(null)
    setBusy('batch')
    try {
      const res = await invoke<{ directory: string; result: BatchRunResult } | null>(
        'run_recipe_batch',
        {
          inputs: batchPaths,
          recipe: currentRecipe(),
          options: {
            format: batchFormat,
            bom: batchBom,
            suffix: batchSuffix,
            overwrite: batchOverwrite,
          },
        },
      )
      if (res) {
        setBatchRes(res.result)
        setMessage(
          `Lote terminado en ${res.directory}: ${res.result.succeeded} OK, ${res.result.failed} con error.`,
        )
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
    if (busy === 'run' && !canceling) {
      setCanceling(true)
      void request('cancel', { id: doc.id }).catch((e) => {
        setError(String(e))
        setCanceling(false)
      })
    }
  }

  const openFilePaths = docs.map((d) => d.info.path).filter((p): p is string => !!p)

  return (
    <Dialog
      wide
      title={'Automatización y recetas — «' + doc.info.name + '»'}
      icon={<Workflow />}
      close={cancelOrClose}
    >
      <datalist id={colListId}>
        {doc.info.columns.map((c, i) => (
          <option key={i} value={c.name} />
        ))}
      </datalist>
      <div className="modalcontent formstack diffbody">
        <div className="audittabs" role="tablist" aria-label="Automatización">
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'editor'}
            className={'btn' + (tab === 'editor' ? ' on' : '')}
            disabled={!!busy}
            onClick={() => {
              setTab('editor')
              setError('')
            }}
          >
            Editor de receta
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'batch'}
            className={'btn' + (tab === 'batch' ? ' on' : '')}
            disabled={!!busy}
            onClick={() => {
              setTab('batch')
              setError('')
            }}
          >
            Ejecutar en lote
          </button>
        </div>

        <div className="profiletools">
          <select
            aria-label="Recetas guardadas"
            value=""
            disabled={!!busy}
            onChange={(e) => {
              const found = library[Number(e.target.value)]
              if (found) {
                setName(found.name)
                setSteps(found.steps)
                setRunRes(null)
                setMessage(`Receta «${found.name}» cargada.`)
              }
            }}
          >
            <option value="" disabled>
              {library.length ? 'Cargar receta…' : 'Sin recetas'}
            </option>
            {library.map((r, i) => (
              <option key={r.name} value={i}>
                {r.name} ({r.steps.length})
              </option>
            ))}
          </select>
          <input
            aria-label="Nombre de la receta"
            placeholder="Nombre de la receta"
            disabled={!!busy}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
          <button
            type="button"
            className="btn"
            disabled={!!busy || !name.trim() || !steps.length}
            onClick={() => saveLocal(false)}
          >
            {library.some((r) => r.name === name.trim()) ? 'Actualizar' : 'Guardar'}
          </button>
          {library.some((r) => r.name === name.trim()) && (
            <button type="button" className="btn" disabled={!!busy} onClick={() => saveLocal(true)}>
              Eliminar
            </button>
          )}
          <button type="button" className="btn" disabled={!!busy} onClick={() => void importJson()}>
            Importar JSON…
          </button>
          <button
            type="button"
            className="btn"
            disabled={!!busy || !steps.length}
            onClick={() => void exportJson()}
          >
            Exportar JSON…
          </button>
        </div>

        {tab === 'editor' ? (
          <>
            <div className="profiletools">
              <select
                aria-label="Tipo de paso a añadir"
                disabled={!!busy}
                value={newKind}
                onChange={(e) => setNewKind(e.target.value as StepKind)}
              >
                {(Object.keys(stepLabels) as StepKind[]).map((k) => (
                  <option key={k} value={k}>
                    {stepLabels[k]}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className="btn"
                disabled={!!busy}
                onClick={() => {
                  setSteps([...steps, makeDefaultStep(newKind, firstCol, secondCol)])
                  setRunRes(null)
                }}
              >
                <Plus />
                Añadir paso
              </button>
            </div>

            <div className="recipelist">
              {!steps.length && (
                <div className="hint">Añade uno o varios pasos para crear una receta reutilizable.</div>
              )}
              {steps.map((step, idx) => (
                <div className="recipestep" key={idx}>
                  <div className="stephead">
                    <strong>
                      {idx + 1}. {stepLabels[step.kind]}
                    </strong>
                    <div className="concatmove">
                      <button
                        type="button"
                        className="icon"
                        aria-label={'Subir paso ' + (idx + 1)}
                        disabled={!!busy || idx === 0}
                        onClick={() => moveStep(idx, -1)}
                      >
                        <ArrowUp />
                      </button>
                      <button
                        type="button"
                        className="icon"
                        aria-label={'Bajar paso ' + (idx + 1)}
                        disabled={!!busy || idx === steps.length - 1}
                        onClick={() => moveStep(idx, 1)}
                      >
                        <ArrowDown />
                      </button>
                      <button
                        type="button"
                        className="icon"
                        aria-label={'Quitar paso ' + (idx + 1)}
                        disabled={!!busy}
                        onClick={() => {
                          setSteps(steps.filter((_, i) => i !== idx))
                          setRunRes(null)
                        }}
                      >
                        <Trash2 />
                      </button>
                    </div>
                  </div>
                  <div className="stepfields">
                    {step.kind === 'transform_column' && (
                      <>
                        <input
                          list={colListId}
                          aria-label={'Columna paso ' + (idx + 1)}
                          placeholder="Columna"
                          value={step.column}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                        />
                        <select
                          aria-label={'Operación paso ' + (idx + 1)}
                          value={step.op}
                          onChange={(e) => updateStep(idx, { ...step, op: e.target.value as TransformOp })}
                        >
                          <option value="trim">Recortar espacios</option>
                          <option value="collapse_spaces">Normalizar espacios</option>
                          <option value="upper">MAYÚSCULAS</option>
                          <option value="lower">minúsculas</option>
                          <option value="title">Tipo Título</option>
                          <option value="comma_to_dot">Coma a punto</option>
                          <option value="dot_to_comma">Punto a coma</option>
                        </select>
                      </>
                    )}
                    {step.kind === 'replace' && (
                      <>
                        <input
                          list={colListId}
                          placeholder="Columna (vacío = todas)"
                          value={step.column ?? ''}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value || null })}
                        />
                        <input
                          placeholder="Buscar"
                          value={step.find}
                          onChange={(e) => updateStep(idx, { ...step, find: e.target.value })}
                        />
                        <input
                          placeholder="Reemplazar por"
                          value={step.replace}
                          onChange={(e) => updateStep(idx, { ...step, replace: e.target.value })}
                        />
                        <label className="check">
                          <input
                            type="checkbox"
                            checked={step.regex}
                            onChange={(e) => updateStep(idx, { ...step, regex: e.target.checked })}
                          />
                          Regex
                        </label>
                      </>
                    )}
                    {step.kind === 'deduplicate' && (
                      <>
                        <label>
                          <input
                            type="checkbox"
                            checked={step.caseSensitive !== false}
                            onChange={(e) => updateStep(idx, { ...step, caseSensitive: e.target.checked })}
                          />
                          Distinguir mayúsculas
                        </label>
                        <ColumnList
                          placeholder="Columnas clave separadas por coma"
                          columns={step.columns}
                          onChange={(columns) => updateStep(idx, { ...step, columns })}
                        />
                      </>
                    )}
                    {step.kind === 'formula' && (
                      <>
                        <input
                          aria-label={'Expresión paso ' + (idx + 1)}
                          placeholder="Ej.: [Precio] * 2"
                          value={step.expression}
                          onChange={(e) => updateStep(idx, { ...step, expression: e.target.value })}
                        />
                        <input
                          aria-label={'Nueva columna paso ' + (idx + 1)}
                          placeholder="Nueva columna"
                          value={step.newColumnName ?? ''}
                          onChange={(e) =>
                            updateStep(idx, {
                              ...step,
                              targetColumn: null,
                              newColumnName: e.target.value,
                            })
                          }
                        />
                      </>
                    )}
                    {step.kind === 'split_column' && (
                      <>
                        <input
                          list={colListId}
                          placeholder="Columna"
                          value={step.column}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                        />
                        <input
                          placeholder="Separador"
                          value={step.delimiter}
                          onChange={(e) => updateStep(idx, { ...step, delimiter: e.target.value })}
                        />
                        <SplitLimit index={idx} step={step} update={(next) => updateStep(idx, next)} />
                      </>
                    )}
                    {step.kind === 'merge_columns' && (
                      <>
                        <ColumnList
                          placeholder="Columnas (separadas por coma)"
                          columns={step.columns}
                          onChange={(columns) => updateStep(idx, { ...step, columns })}
                        />
                        <input
                          placeholder="Separador"
                          value={step.separator}
                          onChange={(e) => updateStep(idx, { ...step, separator: e.target.value })}
                        />
                        <input
                          placeholder="Nueva columna"
                          value={step.newName}
                          onChange={(e) => updateStep(idx, { ...step, newName: e.target.value })}
                        />
                      </>
                    )}
                    {step.kind === 'fill_blanks' && (
                      <>
                        <input
                          list={colListId}
                          placeholder="Columna"
                          value={step.column}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                        />
                        <select
                          value={step.mode}
                          onChange={(e) =>
                            updateStep(idx, {
                              ...step,
                              mode: e.target.value as 'down' | 'up' | 'constant',
                            })
                          }
                        >
                          <option value="down">Hacia abajo</option>
                          <option value="up">Hacia arriba</option>
                          <option value="constant">Valor fijo</option>
                        </select>
                        {step.mode === 'constant' && (
                          <input
                            placeholder="Valor"
                            value={step.value}
                            onChange={(e) => updateStep(idx, { ...step, value: e.target.value })}
                          />
                        )}
                      </>
                    )}
                    {step.kind === 'regex_extract' && (
                      <>
                        <input
                          list={colListId}
                          placeholder="Columna"
                          value={step.column}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                        />
                        <input
                          placeholder="Regex"
                          value={step.pattern}
                          onChange={(e) => updateStep(idx, { ...step, pattern: e.target.value })}
                        />
                        <input
                          placeholder="Nueva columna"
                          value={step.newName}
                          onChange={(e) => updateStep(idx, { ...step, newName: e.target.value })}
                        />
                      </>
                    )}
                    {step.kind === 'filter_keep' && (
                      <>
                        <input
                          list={colListId}
                          placeholder="Columna"
                          value={step.column}
                          onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                        />
                        <select
                          value={step.op}
                          onChange={(e) => updateStep(idx, { ...step, op: e.target.value })}
                        >
                          <option value="notEmpty">no está vacío</option>
                          <option value="empty">está vacío</option>
                          <option value="contains">contiene</option>
                          <option value="eq">es igual a</option>
                          <option value="gt">mayor que</option>
                          <option value="lt">menor que</option>
                        </select>
                        <input
                          placeholder="Valor"
                          value={step.value}
                          onChange={(e) => updateStep(idx, { ...step, value: e.target.value })}
                        />
                      </>
                    )}
                    {step.kind === 'add_column' && (
                      <>
                        <input
                          placeholder="Nombre"
                          value={step.name}
                          onChange={(e) => updateStep(idx, { ...step, name: e.target.value })}
                        />
                        <input
                          placeholder="Valor inicial"
                          value={step.initial}
                          onChange={(e) => updateStep(idx, { ...step, initial: e.target.value })}
                        />
                      </>
                    )}
                    {step.kind === 'remove_column' && (
                      <input
                        list={colListId}
                        placeholder="Columna a eliminar"
                        value={step.column}
                        onChange={(e) => updateStep(idx, { ...step, column: e.target.value })}
                      />
                    )}
                  </div>
                </div>
              ))}
            </div>

            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn"
                disabled={!!busy || !steps.length}
                onClick={() => void validateOrRun(false)}
              >
                {busy === 'validate' ? 'Validando…' : 'Validar receta'}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={!!busy || !steps.length}
                onClick={() => void validateOrRun(true)}
              >
                {busy === 'run' ? 'Ejecutando…' : 'Ejecutar en archivo actual'}
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="profiletools">
              <button type="button" className="btn" disabled={!!busy} onClick={() => void pickBatchFiles()}>
                Seleccionar archivos…
              </button>
              {openFilePaths.length > 0 && (
                <button
                  type="button"
                  className="btn"
                  disabled={!!busy}
                  onClick={() => {
                    setBatchPaths((prev) => Array.from(new Set([...prev, ...openFilePaths])))
                    setBatchRes(null)
                  }}
                >
                  Usar archivos abiertos ({openFilePaths.length})
                </button>
              )}
            </div>
            {batchPaths.length > 0 && (
              <div className="concatlist">
                {batchPaths.map((p) => (
                  <div className="concatitem" key={p}>
                    <span className="ellipsis" title={p}>
                      {p}
                    </span>
                    <button
                      type="button"
                      className="icon"
                      aria-label={'Quitar ' + p}
                      disabled={!!busy}
                      onClick={() => setBatchPaths(batchPaths.filter((x) => x !== p))}
                    >
                      <Trash2 />
                    </button>
                  </div>
                ))}
              </div>
            )}
            <div className="readoptions joinoptions">
              <label>
                Formato de salida
                <select
                  aria-label="Formato de lote"
                  disabled={!!busy}
                  value={batchFormat}
                  onChange={(e) => setBatchFormat(e.target.value as BatchOptions['format'])}
                >
                  <option value="csv">CSV (coma)</option>
                  <option value="tsv">TSV (tabulador)</option>
                  <option value="xlsx">Excel (.xlsx)</option>
                  <option value="json">JSON</option>
                  <option value="jsonl">JSON Lines</option>
                </select>
              </label>
              <label>
                Sufijo de archivo
                <input
                  aria-label="Sufijo de lote"
                  disabled={!!busy}
                  value={batchSuffix}
                  onChange={(e) => setBatchSuffix(e.target.value)}
                />
              </label>
            </div>
            <div className="replacechecks">
              <label className="check">
                <input
                  type="checkbox"
                  checked={batchBom}
                  disabled={!!busy}
                  onChange={(e) => setBatchBom(e.target.checked)}
                />
                Añadir BOM UTF-8
              </label>
              <label className="check">
                <input
                  type="checkbox"
                  checked={batchOverwrite}
                  disabled={!!busy}
                  onChange={(e) => setBatchOverwrite(e.target.checked)}
                />
                Sobrescribir existentes
              </label>
            </div>
            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn primary"
                disabled={!!busy || !steps.length || !batchPaths.length}
                onClick={() => void executeBatch()}
              >
                {busy === 'batch' ? 'Procesando lote…' : 'Elegir carpeta y ejecutar lote…'}
              </button>
            </div>
          </>
        )}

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

        {tab === 'editor' && runRes && (
          <div className="grouptablewrap">
            <table className="grouptable">
              <thead>
                <tr>
                  <th>Paso</th>
                  <th>Resumen</th>
                  <th style={{ textAlign: 'right' }}>Filas</th>
                  <th style={{ textAlign: 'right' }}>Columnas</th>
                </tr>
              </thead>
              <tbody>
                {runRes.steps.map((s) => (
                  <tr key={s.index}>
                    <td>{s.index + 1}</td>
                    <td>{s.summary}</td>
                    <td style={{ textAlign: 'right' }}>{n(s.rowsAfter)}</td>
                    <td style={{ textAlign: 'right' }}>{n(s.columnsAfter)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {tab === 'batch' && batchRes && (
          <div className="grouptablewrap">
            <table className="grouptable">
              <thead>
                <tr>
                  <th>Archivo</th>
                  <th>Salida</th>
                  <th style={{ textAlign: 'right' }}>Filas</th>
                  <th>Estado</th>
                </tr>
              </thead>
              <tbody>
                {batchRes.files.map((f, i) => (
                  <tr key={i}>
                    <td>{f.inputName}</td>
                    <td>{f.outputName ?? '—'}</td>
                    <td style={{ textAlign: 'right' }}>{f.ok ? n(f.rowsOut) : '—'}</td>
                    <td>{f.ok ? 'OK' : (f.error ?? 'Error')}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
      <footer>
        <button
          className="btn"
          disabled={canceling || (busy !== null && busy !== 'run')}
          onClick={cancelOrClose}
        >
          {busy === 'run' ? 'Cancelar' : busy ? 'Procesando…' : 'Cerrar'}
        </button>
      </footer>
    </Dialog>
  )
}
