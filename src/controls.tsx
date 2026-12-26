import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  Plus,
  Trash2,
  X,
  CalendarDays,
  Hash,
  Type,
  CircleDot,
  ListFilter,
  Settings2,
  Keyboard,
  Bookmark,
  ArrowDownToLine,
  ArrowDownUp,
  BarChart3,
  AlertTriangle,
  ReplaceAll,
} from 'lucide-react'
import {
  type Column,
  type ColumnStats,
  type Query,
  type ReplaceResult,
  type Rule,
  type Mode,
  type Sort,
  type SaveOptions,
  type Prefs,
  themes,
  request,
  ops,
  newRule,
  clean,
  mod,
  n,
  splitList,
  joinList,
} from './model'

export function Dialog({
  title,
  icon,
  children,
  close,
  wide = false,
}: {
  title: string
  icon: ReactNode
  children: ReactNode
  close: () => void
  wide?: boolean
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const d = ref.current!
    d.showModal()
    d.querySelector<HTMLElement>('[data-initial]')?.focus()
    return () => d.close()
  }, [])
  return (
    <dialog
      ref={ref}
      className={wide ? 'wide' : ''}
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
      onMouseDown={(e) => {
        if (e.target === ref.current) close()
      }}
    >
      <div className="dialogbody">
        <header>
          {icon}
          <h2>{title}</h2>
          <button aria-label="Cerrar" className="icon" onClick={close}>
            <X />
          </button>
        </header>
        {children}
      </div>
    </dialog>
  )
}

export function ColIcon({ kind }: { kind: Column['kind'] }) {
  const Icon = { text: Type, date: CalendarDays, number: Hash, status: CircleDot }[kind]
  return <Icon className="typeIcon" />
}

function ModeSelect({
  value,
  change,
  groups = false,
}: {
  value: Mode
  change: (m: Mode) => void
  groups?: boolean
}) {
  return (
    <select
      aria-label={groups ? 'Combinar grupos' : 'Combinar condiciones'}
      className="mode"
      value={value}
      onChange={(e) => change(e.target.value as Mode)}
    >
      <option value="all">{groups ? 'Todos los grupos' : 'Todas las condiciones'} (Y)</option>
      <option value="any">{groups ? 'Algún grupo' : 'Alguna condición'} (O)</option>
    </select>
  )
}
export function Filters({
  id,
  query,
  columns,
  column,
  close,
  apply,
}: {
  id: number
  query: Query
  columns: Column[]
  column?: number
  close: () => void
  apply: (q: Query) => void
}) {
  const [q, set] = useState<Query>(() => ({
    ...query,
    groups:
      column !== undefined
        ? [...query.groups, { mode: 'all', rules: [newRule(column)] }]
        : query.groups.length
          ? query.groups
          : [{ mode: 'all', rules: [newRule()] }],
  }))
  const [validation, setValidation] = useState('')
  const [samples, setSamples] = useState<Record<number, string[]>>({})
  const [choosing, choose] = useState<string>()
  const wanted = [...new Set(q.groups.flatMap((g) => g.rules.map((r) => r.column)))].join(',')
  useEffect(() => {
    if (!wanted) return
    for (const column of wanted.split(',').map(Number)) {
      if (samples[column]) continue
      request<string[]>('suggestions', { id, column })
        .then((values) => setSamples((prev) => ({ ...prev, [column]: values })))
        .catch(() => {})
    }
  }, [wanted, id])
  async function submit() {
    try {
      await request('validate', { id, query: q })
      apply(q)
      close()
    } catch (e) {
      setValidation(String(e))
    }
  }
  const change = (mutate: (draft: Query) => void) =>
    set((prev) => {
      const next = structuredClone(prev)
      mutate(next)
      return next
    })
  return (
    <Dialog wide title="Filtros avanzados" icon={<ListFilter />} close={close}>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void submit()
        }}
      >
        <div className="modalcontent rules">
          {q.groups.length > 1 && (
            <div className="line">
              <span>Mostrar las filas que cumplan</span>
              <ModeSelect groups value={q.mode} change={(mode) => set({ ...q, mode })} />
            </div>
          )}
          {q.groups.map((g, i) => (
            <div className="group" key={i}>
              <div className="line">
                <b>Grupo {i + 1}</b>
                <ModeSelect
                  value={g.mode}
                  change={(v) =>
                    change((d) => {
                      d.groups[i].mode = v
                    })
                  }
                />
                <span className="grow" />
                <button
                  type="button"
                  className="icon"
                  title="Eliminar grupo"
                  onClick={() => change((d) => d.groups.splice(i, 1))}
                >
                  <Trash2 />
                </button>
              </div>
              {g.rules.map((r, j) => {
                const patch = (p: Partial<Rule>) => change((d) => Object.assign(d.groups[i].rules[j], p))
                const groupKey = i + '-' + j,
                  list = ['in', 'notIn'].includes(r.op),
                  suggested = samples[r.column] ?? []
                const selected = splitList(r.value)
                const noValue = ['empty', 'notEmpty'].includes(r.op),
                  range = r.op === 'between'
                const placeholder = ['in', 'notIn'].includes(r.op)
                  ? 'Madrid|Bilbao'
                  : r.op === 'regex'
                    ? '^PED-[0-9]+$'
                    : columns[r.column]?.kind === 'date'
                      ? 'AAAA-MM-DD'
                      : range
                        ? 'Desde'
                        : 'Valor'
                return (
                  <div key={j}>
                    <div className="rule">
                      <select
                        aria-label="Columna"
                        value={r.column}
                        onChange={(e) => patch({ column: Number(e.target.value) })}
                      >
                        {columns.map((c, k) => (
                          <option key={k} value={k}>
                            {c.name}
                          </option>
                        ))}
                      </select>
                      <select
                        aria-label="Operador"
                        value={r.op}
                        onChange={(e) => patch({ op: e.target.value })}
                      >
                        {Object.entries(ops).map(([v, name]) => (
                          <option key={v} value={v}>
                            {name}
                          </option>
                        ))}
                      </select>
                      <div className="values">
                        {!noValue && (
                          <input
                            required
                            data-initial={i === q.groups.length - 1 && j === 0 ? '' : undefined}
                            aria-label="Valor"
                            list={list || r.op === 'regex' ? undefined : 'sample-' + r.column}
                            value={r.value}
                            placeholder={placeholder}
                            onChange={(e) => patch({ value: e.target.value })}
                          />
                        )}
                        {list && suggested.length > 0 && (
                          <button
                            type="button"
                            className="btn pickvalues"
                            title="Sugerir valores"
                            onClick={() => choose(choosing === groupKey ? undefined : groupKey)}
                          >
                            Elegir
                          </button>
                        )}
                        {range && (
                          <input
                            required
                            aria-label="Hasta"
                            placeholder="Hasta"
                            value={r.value2}
                            onChange={(e) => patch({ value2: e.target.value })}
                          />
                        )}
                      </div>
                      <button
                        type="button"
                        title="Quitar condición"
                        className="icon"
                        onClick={() =>
                          change((d) => {
                            d.groups[i].rules.splice(j, 1)
                            if (!d.groups[i].rules.length) d.groups.splice(i, 1)
                          })
                        }
                      >
                        <X />
                      </button>
                    </div>
                    {list && choosing === groupKey && (
                      <div className="suggestions">
                        <div className="hint">Valores de las primeras 2048 filas</div>
                        <div>
                          {suggested.map((value) => (
                            <button
                              type="button"
                              key={value}
                              className={'chip' + (selected.includes(value) ? ' picked' : '')}
                              onClick={() =>
                                patch({
                                  value: joinList(
                                    selected.includes(value)
                                      ? selected.filter((v) => v !== value)
                                      : [...selected, value],
                                  ),
                                })
                              }
                            >
                              {value}
                            </button>
                          ))}
                        </div>
                      </div>
                    )}
                  </div>
                )
              })}
              <button
                type="button"
                className="link"
                onClick={() => change((d) => d.groups[i].rules.push(newRule()))}
              >
                <Plus />
                Añadir condición
              </button>
            </div>
          ))}
          <div className="line">
            <button
              className="btn"
              type="button"
              onClick={() => change((d) => d.groups.push({ mode: 'all', rules: [newRule()] }))}
            >
              <Plus />
              Añadir grupo
            </button>
            <span className="grow" />
            <label className="check">
              <input
                type="checkbox"
                checked={q.caseSensitive}
                onChange={(e) => set({ ...q, caseSensitive: e.target.checked })}
              />
              Distinguir mayúsculas
            </label>
          </div>
          {Object.entries(samples).map(([col, values]) => (
            <datalist key={col} id={'sample-' + col}>
              {values.map((v) => (
                <option key={v} value={v} />
              ))}
            </datalist>
          ))}
          {validation && (
            <div role="alert" className="validation">
              {validation}
            </div>
          )}
          <div className="hint">
            Usa | para separar valores de una lista (usa \| para un | literal). Los rangos incluyen ambos
            límites. Para fechas, usa AAAA-MM-DD o DD/MM/AAAA.
          </div>
        </div>
        <footer>
          <button
            className="link"
            type="button"
            onClick={() => {
              apply({ ...clean(), search: q.search })
              close()
            }}
          >
            Limpiar filtros
          </button>
          <span className="grow" />
          <button className="btn" type="button" onClick={close}>
            Cancelar
          </button>
          <button type="submit" className="btn primary">
            Aplicar filtros
          </button>
        </footer>
      </form>
    </Dialog>
  )
}

export function SortDialog({
  sorts,
  cols,
  apply,
  close,
}: {
  sorts: Sort[]
  cols: Column[]
  apply: (s: Sort[]) => void
  close: () => void
}) {
  const [list, setList] = useState<Sort[]>(() => (sorts.length ? sorts : [{ column: 0, desc: false }]))
  const updateAt = (index: number, patch: Partial<Sort>) =>
    setList((prev) => prev.map((item, i) => (i === index ? { ...item, ...patch } : item)))
  const available = cols.findIndex((_, i) => !list.some((s) => s.column === i))
  return (
    <Dialog wide title="Ordenar filas" icon={<ArrowDownUp />} close={close}>
      <div className="modalcontent formstack">
        {list.map((state, i) => (
          <div className="sortrow" key={i}>
            <span className="sortlabel">{i === 0 ? 'Ordenar por' : 'Luego por'}</span>
            <label>
              {i === 0 && 'Columna'}
              <select
                data-initial={i === 0 ? '' : undefined}
                aria-label={i === 0 ? 'Columna' : `Columna ${i + 1}`}
                value={state.column}
                onChange={(e) => updateAt(i, { column: Number(e.target.value) })}
              >
                {cols.map((c, idx) => (
                  <option key={idx} value={idx}>
                    {c.name}
                  </option>
                ))}
              </select>
            </label>
            <label>
              {i === 0 && 'Orden'}
              <select
                aria-label={i === 0 ? 'Orden' : `Orden ${i + 1}`}
                value={state.desc ? 'desc' : 'asc'}
                onChange={(e) => updateAt(i, { desc: e.target.value === 'desc' })}
              >
                <option value="asc">Ascendente</option>
                <option value="desc">Descendente</option>
              </select>
            </label>
            {list.length > 1 && (
              <button
                type="button"
                className="icon"
                title="Quitar criterio"
                onClick={() => setList((prev) => prev.filter((_, idx) => idx !== i))}
              >
                <X />
              </button>
            )}
          </div>
        ))}
        {available !== -1 && (
          <div>
            <button
              type="button"
              className="btn"
              onClick={() => setList((prev) => [...prev, { column: available, desc: false }])}
            >
              <Plus />
              Añadir criterio
            </button>
          </div>
        )}
      </div>
      <footer>
        {sorts.length > 0 && (
          <button
            className="link"
            onClick={() => {
              apply([])
              close()
            }}
          >
            Quitar orden
          </button>
        )}
        <span className="grow" />
        <button
          className="btn primary"
          onClick={() => {
            const seen = new Set<number>()
            const dedup = list.filter((s) => {
              if (seen.has(s.column)) return false
              seen.add(s.column)
              return true
            })
            apply(dedup)
            close()
          }}
        >
          Ordenar
        </button>
      </footer>
    </Dialog>
  )
}

export function ReplaceDialog({
  id,
  cols,
  hasFilter,
  onApplied,
  close,
}: {
  id: number
  cols: Column[]
  hasFilter: boolean
  onApplied: (result: ReplaceResult) => void
  close: () => void
}) {
  const [find, setFind] = useState('')
  const [replace, setReplace] = useState('')
  const [column, setColumn] = useState<string>('')
  const [caseSensitive, setCaseSensitive] = useState(false)
  const [regex, setRegex] = useState(false)
  const [filteredOnly, setFilteredOnly] = useState(hasFilter)
  const [preview, setPreview] = useState<ReplaceResult | null>(null)
  const [error, setError] = useState('')
  const [running, setRunning] = useState(false)

  useEffect(() => {
    if (!find) {
      setPreview(null)
      setError('')
      return
    }
    let stale = false
    const timer = window.setTimeout(() => {
      request<ReplaceResult>('replace', {
        id,
        options: {
          find,
          replace,
          column: column === '' ? null : Number(column),
          caseSensitive,
          regex,
          filteredOnly: hasFilter && filteredOnly,
          dryRun: true,
        },
      })
        .then((res) => {
          if (!stale) {
            setPreview(res)
            setError('')
          }
        })
        .catch((e) => {
          if (!stale) {
            setPreview(null)
            setError(String(e))
          }
        })
    }, 180)
    return () => {
      stale = true
      window.clearTimeout(timer)
    }
  }, [id, find, replace, column, caseSensitive, regex, filteredOnly, hasFilter])

  async function submit() {
    if (!find || running || preview?.capped) return
    setRunning(true)
    setError('')
    try {
      const res = await request<ReplaceResult>('replace', {
        id,
        options: {
          find,
          replace,
          column: column === '' ? null : Number(column),
          caseSensitive,
          regex,
          filteredOnly: hasFilter && filteredOnly,
          dryRun: false,
        },
      })
      onApplied(res)
      close()
    } catch (e) {
      setError(String(e))
      setRunning(false)
    }
  }

  return (
    <Dialog wide title="Buscar y reemplazar" icon={<ReplaceAll />} close={() => !running && close()}>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void submit()
        }}
      >
        <div className="modalcontent formstack">
          <div className="readoptions">
            <label>
              Buscar
              <input
                data-initial
                required
                value={find}
                placeholder={regex ? 'Expresión regular…' : 'Texto a buscar…'}
                onChange={(e) => setFind(e.target.value)}
              />
            </label>
            <label>
              Reemplazar por
              <input
                value={replace}
                placeholder="Nuevo texto (vacío para borrar)"
                onChange={(e) => setReplace(e.target.value)}
              />
            </label>
          </div>
          <label>
            Columna
            <select aria-label="Columna" value={column} onChange={(e) => setColumn(e.target.value)}>
              <option value="">Todas las columnas</option>
              {cols.map((c, i) => (
                <option key={i} value={String(i)}>
                  {c.name}
                </option>
              ))}
            </select>
          </label>
          <div className="replacechecks">
            <label className="check">
              <input
                type="checkbox"
                checked={caseSensitive}
                onChange={(e) => setCaseSensitive(e.target.checked)}
              />
              Distinguir mayúsculas
            </label>
            <label className="check">
              <input type="checkbox" checked={regex} onChange={(e) => setRegex(e.target.checked)} />
              Expresión regular
            </label>
            {hasFilter && (
              <label className="check">
                <input
                  type="checkbox"
                  checked={filteredOnly}
                  onChange={(e) => setFilteredOnly(e.target.checked)}
                />
                Solo en la vista actual
              </label>
            )}
          </div>
          {error && (
            <div role="alert" className="validation">
              {error}
            </div>
          )}
          {preview && !error && (
            <div className={preview.capped ? 'readwarning' : 'replacepreview'} role="status">
              {preview.capped ? (
                <>
                  <AlertTriangle />
                  Supera el límite de 200.000 celdas en memoria. Filtra primero la tabla para acotarlo.
                </>
              ) : preview.cells === 0 ? (
                'No hay cambios que aplicar con ese criterio.'
              ) : (
                `${n(preview.matches)} ${preview.matches === 1 ? 'coincidencia' : 'coincidencias'} en ${n(preview.cells)} ${preview.cells === 1 ? 'celda' : 'celdas'} (${n(preview.rows)} ${preview.rows === 1 ? 'fila' : 'filas'}).`
              )}
            </div>
          )}
          <div className="hint">
            Todos los cambios se aplican juntos y pueden revertirse con un solo Deshacer. El archivo original
            permanece intacto.
          </div>
        </div>
        <footer>
          <button type="button" className="btn" disabled={running} onClick={close}>
            Cancelar
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={!find || running || !!preview?.capped || (preview !== null && preview.cells === 0)}
          >
            Reemplazar todo
          </button>
        </footer>
      </form>
    </Dialog>
  )
}

export function Preferences({
  prefs,
  set,
  close,
}: {
  prefs: Prefs
  set: (p: Prefs) => void
  close: () => void
}) {
  return (
    <Dialog wide title="Preferencias" icon={<Settings2 />} close={close}>
      <div className="modalcontent formstack">
        <label>
          Apariencia
          <select
            value={prefs.theme}
            onChange={(e) => set({ ...prefs, theme: e.target.value as Prefs['theme'] })}
          >
            <option value="system">Como el sistema</option>
            <optgroup label="Temas claros">
              {themes
                .filter((t) => t.group === 'light')
                .map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.name}
                  </option>
                ))}
            </optgroup>
            <optgroup label="Temas oscuros">
              {themes
                .filter((t) => t.group === 'dark')
                .map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.name}
                  </option>
                ))}
            </optgroup>
          </select>
        </label>
        <div className="themegrid" role="group" aria-label="Temas visuales">
          {themes.map((t) => (
            <button
              key={t.id}
              type="button"
              className="themecard"
              aria-pressed={prefs.theme === t.id}
              onClick={() => set({ ...prefs, theme: t.id })}
            >
              <span className="themeswatch" aria-hidden="true">
                <i style={{ background: t.swatches[1] }} />
                <span style={{ background: t.swatches[0] }}>
                  <b style={{ background: t.swatches[2] }} />
                  <em style={{ background: t.swatches[3] }} />
                </span>
              </span>
              <span className="ellipsis">{t.name}</span>
            </button>
          ))}
        </div>
        <label>
          Altura de las filas
          <select
            value={prefs.density}
            onChange={(e) => set({ ...prefs, density: e.target.value as Prefs['density'] })}
          >
            <option value="compact">Compacta</option>
            <option value="normal">Normal</option>
            <option value="wide">Amplia</option>
          </select>
        </label>
        <label className="check">
          <input
            type="checkbox"
            checked={prefs.sample}
            onChange={(e) => set({ ...prefs, sample: e.target.checked })}
          />
          Mostrar el ejemplo al iniciar Folio
        </label>
      </div>
      <footer>
        <button className="btn primary" onClick={close}>
          Listo
        </button>
      </footer>
    </Dialog>
  )
}
export function Shortcuts({ close }: { close: () => void }) {
  return (
    <Dialog title="Atajos de teclado" icon={<Keyboard />} close={close}>
      <div className="modalcontent shortcuts">
        {[
          ['Abrir archivo', mod + ' O'],
          ['Abrir con vista previa', mod + ' ⇧ O'],
          ['Buscar', mod + ' F'],
          ['Buscar y reemplazar', mod + ' H'],
          ['Filtros avanzados', mod + ' ⇧ F'],
          ['Ordenar por varias columnas', '⇧ Clic en cabecera'],
          ['Ir a una fila', mod + ' G'],
          ['Editar celda', 'Intro o doble clic'],
          ['Salto de línea', '⇧ Intro'],
          ['Confirmar edición', 'Intro'],
          ['Cancelar', 'Esc'],
          ['Copiar / pegar', mod + ' C / V'],
          ['Deshacer / rehacer', mod + ' Z / ⇧ Z'],
          ['Guardar copia', mod + ' S'],
        ].map(([label, key]) => (
          <div key={key}>
            {label}
            <kbd>{key}</kbd>
          </div>
        ))}
      </div>
    </Dialog>
  )
}
export function NameDialog({
  close,
  apply,
  initial = '',
  title = 'Guardar vista',
}: {
  close: () => void
  apply: (name: string) => void
  initial?: string
  title?: string
}) {
  const [name, set] = useState(initial)
  return (
    <Dialog title={title} icon={<Bookmark />} close={close}>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          if (name.trim()) {
            apply(name.trim())
            close()
          }
        }}
      >
        <div className="modalcontent formstack">
          <label>
            Nombre de la vista
            <input
              data-initial
              placeholder="Mi vista"
              required
              maxLength={70}
              value={name}
              onChange={(e) => set(e.target.value)}
            />
          </label>
          <div className="hint">
            Se guardan la búsqueda, los filtros y el orden en este equipo para este archivo.
          </div>
        </div>
        <footer>
          <button className="btn" type="button" onClick={close}>
            Cancelar
          </button>
          <button className="btn primary" disabled={!name.trim()}>
            Guardar
          </button>
        </footer>
      </form>
    </Dialog>
  )
}
export function SaveDialog({
  count,
  total,
  hasView,
  hiddenCount,
  totalColumns,
  defaultFormat = 'csv',
  apply,
  close,
}: {
  count: string
  total: string
  hasView: boolean
  hiddenCount: number
  totalColumns: number
  defaultFormat?: SaveOptions['format']
  apply: (options: SaveOptions) => void
  close: () => void
}) {
  const [filtered, set] = useState(hasView)
  const [format, setFormat] = useState<SaveOptions['format']>(defaultFormat)
  const [bom, setBom] = useState(false)
  const [onlyVisible, setOnlyVisible] = useState(false)
  return (
    <Dialog title="Guardar una copia" icon={<ArrowDownToLine />} close={close}>
      <div className="modalcontent formstack">
        <label>
          Formato
          <select
            aria-label="Formato"
            value={format}
            onChange={(e) => setFormat(e.target.value as SaveOptions['format'])}
          >
            <option value="csv">CSV (valores delimitados)</option>
            <option value="json">JSON (array de objetos)</option>
            <option value="jsonl">JSON Lines (.jsonl)</option>
          </select>
        </label>
        <label className="check">
          <input type="radio" name="save" checked={!filtered} onChange={() => set(false)} />
          Archivo completo · {total} filas en el orden original
        </label>
        <label className="check">
          <input type="radio" name="save" checked={filtered} onChange={() => set(true)} />
          Vista actual · {count} filas en el orden visible
        </label>
        {format === 'csv' && (
          <label className="check">
            <input type="checkbox" checked={bom} onChange={(e) => setBom(e.target.checked)} />
            Añadir BOM UTF-8 (recomendado para abrir en Excel)
          </label>
        )}
        {hiddenCount > 0 && (
          <label className="check">
            <input type="checkbox" checked={onlyVisible} onChange={(e) => setOnlyVisible(e.target.checked)} />
            Exportar solo las columnas visibles ({totalColumns - hiddenCount} de {totalColumns})
          </label>
        )}
        <div className="hint">
          {format === 'csv'
            ? 'La copia incluye las ediciones y conserva el separador en UTF-8. El original permanece intacto.'
            : 'Los números, booleanos, vacíos y objetos/arrays se exportan con su tipo JSON. El original permanece intacto.'}
        </div>
      </div>
      <footer>
        <button className="btn" onClick={close}>
          Cancelar
        </button>
        <button
          className="btn primary"
          onClick={() => {
            close()
            apply({ filtered, bom: format === 'csv' && bom, onlyVisible, format })
          }}
        >
          Elegir destino…
        </button>
      </footer>
    </Dialog>
  )
}

const decimalFmt = new Intl.NumberFormat('es-ES', { maximumFractionDigits: 4 })
const pctFmt = new Intl.NumberFormat('es-ES', { maximumFractionDigits: 1 })
const dec = (v: number | null) => (v === null ? '—' : decimalFmt.format(v))

export function StatsDialog({
  column,
  stats,
  filterValue,
  close,
}: {
  column: Column
  stats: ColumnStats
  filterValue: (value: string) => void
  close: () => void
}) {
  const filledPct = stats.total ? (stats.nonEmpty / stats.total) * 100 : 0
  const maxTop = stats.top[0]?.[1] ?? 1
  return (
    <Dialog wide title={'Estadísticas · ' + column.name} icon={<BarChart3 />} close={close}>
      <div className="modalcontent formstack statsbody">
        <div className="hint">
          {stats.filtered ? 'Calculado sobre la vista filtrada' : 'Calculado sobre el archivo completo'} ·{' '}
          {n(stats.total)} {stats.total === 1 ? 'fila' : 'filas'}
        </div>
        <div className="statsgrid">
          <div className="statcard">
            <span>Con valor</span>
            <b>{n(stats.nonEmpty)}</b>
            <small>{pctFmt.format(filledPct)} %</small>
          </div>
          <div className="statcard">
            <span>Vacías</span>
            <b>{n(stats.empty)}</b>
            <small>{pctFmt.format(stats.total ? 100 - filledPct : 0)} %</small>
          </div>
          <div className="statcard">
            <span>Valores únicos</span>
            <b>{(stats.uniqueCapped ? '≥ ' : '') + n(stats.unique)}</b>
            <small>{stats.uniqueCapped ? 'Límite de conteo alcanzado' : 'Conteo exacto'}</small>
          </div>
          {stats.numericCount > 0 && (
            <div className="statcard">
              <span>Numéricos</span>
              <b>{n(stats.numericCount)}</b>
              <small>
                {stats.numericCount === stats.nonEmpty
                  ? 'Todos los valores'
                  : pctFmt.format((stats.numericCount / Math.max(1, stats.nonEmpty)) * 100) +
                    ' % de rellenas'}
              </small>
            </div>
          )}
        </div>
        {stats.numericCount > 0 && (
          <div className="statsgrid">
            <div className="statcard">
              <span>Suma</span>
              <b>{dec(stats.sum)}</b>
            </div>
            <div className="statcard">
              <span>Media</span>
              <b>{dec(stats.avg)}</b>
            </div>
            <div className="statcard">
              <span>Mínimo</span>
              <b>{dec(stats.min)}</b>
            </div>
            <div className="statcard">
              <span>Máximo</span>
              <b>{dec(stats.max)}</b>
            </div>
          </div>
        )}
        {stats.uniqueCapped ? (
          <div className="readwarning">
            <AlertTriangle />
            Hay más de {n(stats.unique)} valores distintos; se omiten los valores más frecuentes para acotar
            la memoria.
          </div>
        ) : (
          stats.top.length > 0 && (
            <div className="topvalues">
              <div className="pophead">Valores más frecuentes</div>
              {stats.top.map(([value, count]) => (
                <button
                  key={value}
                  type="button"
                  className="toprow"
                  title={'Filtrar por «' + value + '»'}
                  onClick={() => {
                    close()
                    filterValue(value)
                  }}
                >
                  <span className="ellipsis">{value}</span>
                  <span className="topbar">
                    <i style={{ width: Math.max(4, Math.round((count / maxTop) * 100)) + '%' }} />
                  </span>
                  <b>{n(count)}</b>
                </button>
              ))}
            </div>
          )
        )}
      </div>
      <footer>
        <button className="btn primary" onClick={close}>
          Listo
        </button>
      </footer>
    </Dialog>
  )
}
