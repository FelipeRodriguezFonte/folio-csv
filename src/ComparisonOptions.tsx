import { useState } from 'react'
import { type Doc, type DiffRow, type DiffResult, n, persist, persisted, request } from './model'

export type Settings = {
  keys: number[]
  mapping: number[]
  fields?: number[]
  caseSensitive: boolean
  absolute: string
  percent: string
  ignoreSpaces: boolean
  ignoreAccents: boolean
  formats: boolean
}
export function automatic(a: Doc, b: Doc | undefined, sensitive = true): Settings {
  // Match Rust header_pairs: exact names take precedence across the entire schema.
  const mapping = a.info.columns.map(() => -1)
  const used = new Set<number>()
  for (const fold of [false, true]) {
    const key = (name: string) => (fold ? name.toLowerCase() : name)
    const available = new Map<string, number[]>()
    const right = b?.info.columns ?? []
    for (let j = right.length - 1; j >= 0; j--) {
      if (used.has(j)) continue
      const name = key(right[j].name)
      if (!available.has(name)) available.set(name, [])
      available.get(name)!.push(j)
    }
    a.info.columns.forEach((column, i) => {
      if (mapping[i] >= 0) return
      const j = available.get(key(column.name))?.pop()
      if (j !== undefined) {
        mapping[i] = j
        used.add(j)
      }
    })
  }
  return {
    keys: [],
    mapping,
    caseSensitive: sensitive,
    absolute: '',
    percent: '',
    ignoreSpaces: false,
    ignoreAccents: false,
    formats: false,
  }
}

export function asRules(settings: Settings) {
  const { mapping, keys, ignoreSpaces, ignoreAccents, formats, absolute, percent } = settings
  const selected = settings.fields && new Set([...settings.fields, ...keys])
  const pairs = mapping.flatMap((j, i) => (j < 0 || (selected && !selected.has(i)) ? [] : [[i, j]]))
  if (!pairs.length) throw Error('Empareja al menos una columna en las opciones avanzadas.')
  if (new Set(pairs.map((p) => p[1])).size !== pairs.length)
    throw Error('Una columna del segundo archivo está asignada más de una vez.')
  function value(raw: string) {
    const s = raw.trim().replace(',', '.')
    if (s && (!/^(?:\d+\.?\d*|\.\d+)$/.test(s) || !Number.isFinite(Number(s))))
      throw Error('La tolerancia debe ser un número positivo o cero.')
    return Number(s)
  }
  return {
    pairs,
    keys,
    normalization: { ignoreSpaces, ignoreAccents, formats },
    absolute: value(absolute),
    percent: value(percent),
  }
}

type Recipe = { name: string; settings: Settings; disk: boolean }

export function ComparisonOptions({
  a,
  b,
  labelsA,
  settings: s,
  change,
  disk,
  load,
}: {
  a: Doc
  b: Doc
  labelsA: string[]
  settings: Settings
  change: (s: Settings) => void
  disk: boolean
  load: (recipe: Recipe) => void
}) {
  const [name, setName] = useState('')
  const [message, setMessage] = useState('')
  const [search, setSearch] = useState('')
  const [page, setPage] = useState(0)
  const schema = 'comparaciones:' + JSON.stringify([a, b].map((d) => d.info.columns.map((c) => c.name)))
  const [recipes, setRecipes] = useState(() => persisted<Recipe[]>(schema, []))
  const update = (patch: Partial<Settings>) => {
    change({ ...s, ...patch })
    setMessage('')
  }
  const filtered = a.info.columns
    .map((c, i) => ({ ...c, i }))
    .filter((c) => c.name.toLowerCase().includes(search.toLowerCase()))
  function save(remove = false) {
    try {
      const label = name.trim()
      if (!label) return
      const next = recipes.filter((r) => r.name !== label)
      if (!remove) {
        asRules(s)
        next.push({ name: label, settings: s, disk })
      }
      persist(schema, next)
      setRecipes(next)
      setMessage(remove ? 'Configuración eliminada.' : 'Configuración guardada en este equipo.')
      if (remove) setName('')
    } catch (e) {
      setMessage(String(e))
    }
  }
  function mapColumn(i: number, j: number) {
    const mapping = [...s.mapping]
    mapping[i] = j
    update({ mapping, keys: s.keys.filter((k) => mapping[k] >= 0) })
  }
  return (
    <div className="advancedsettings">
      <div className="profiletools">
        <select
          aria-label="Configuraciones de comparación"
          value=""
          onChange={(e) => {
            const profile = recipes[Number(e.target.value)]
            if (profile) {
              setName(profile.name)
              load(profile)
              setMessage('Configuración aplicada.')
            }
          }}
        >
          <option value="" disabled>
            {recipes.length ? 'Cargar configuración…' : 'Sin configuraciones'}
          </option>
          {recipes.map((r, i) => (
            <option key={r.name} value={i}>
              {r.name}
            </option>
          ))}
        </select>
        <input
          placeholder="Nombre de configuración"
          aria-label="Nombre de configuración"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <button className="btn" type="button" disabled={!name.trim()} onClick={() => save()}>
          {recipes.some((r) => r.name === name.trim()) ? 'Actualizar' : 'Guardar'}
        </button>
        {recipes.some((r) => r.name === name.trim()) && (
          <button type="button" className="btn" onClick={() => save(true)}>
            Eliminar
          </button>
        )}
      </div>
      {message && (
        <div role="status" className="hint">
          {message}
        </div>
      )}
      <div className="replacechecks">
        {(
          [
            ['ignoreSpaces', 'Ignorar espacios'],
            ['ignoreAccents', 'Ignorar acentos'],
            ['formats', 'Igualar formatos de fecha y decimal'],
          ] as const
        ).map(([field, label]) => (
          <label className="check" key={field}>
            <input
              type="checkbox"
              checked={s[field]}
              onChange={(e) => update({ [field]: e.target.checked })}
            />
            {label}
          </label>
        ))}
      </div>
      <div className="readoptions">
        <label>
          Tolerancia absoluta
          <input
            inputMode="decimal"
            placeholder="0"
            value={s.absolute}
            onChange={(e) => update({ absolute: e.target.value })}
          />
        </label>
        <label>
          Tolerancia porcentual (%)
          <input
            inputMode="decimal"
            placeholder="0"
            value={s.percent}
            onChange={(e) => update({ percent: e.target.value })}
          />
        </label>
      </div>
      <div className="hint">
        Se admite el mayor de ambos márgenes sobre el valor de origen. Las claves se emparejan sin
        tolerancias.
      </div>
      <div className="hint">
        <b>Clave</b> identifica cada fila. Usa un valor único y estable, como el número de pedido.
        <b> Comparar</b> indica dónde buscar cambios, por ejemplo, en Cliente y Ciudad.
      </div>
      <div className="profiletools">
        <input
          aria-label="Buscar columna de origen"
          placeholder="Buscar columna de origen"
          value={search}
          onChange={(e) => {
            setSearch(e.target.value)
            setPage(0)
          }}
        />
        <button
          className="btn"
          type="button"
          onClick={() =>
            update({ mapping: automatic(a, b, s.caseSensitive).mapping, keys: [], fields: undefined })
          }
        >
          Emparejar por nombre
        </button>
        <button
          className="btn"
          type="button"
          onClick={() => update({ mapping: s.mapping.map(() => -1), keys: [], fields: undefined })}
        >
          Excluir todas
        </button>
      </div>
      <div className="pairmatrix">
        <div className="pairhead">
          <span>Clave</span>
          <span>{a.info.name}</span>
          <span>{b.info.name}</span>
        </div>
        {filtered.slice(page * 25, (page + 1) * 25).map(({ i, name }) => (
          <div key={i}>
            <input
              aria-label={'Clave ' + labelsA[i]}
              type="checkbox"
              disabled={s.mapping[i] < 0}
              checked={s.keys.includes(i)}
              onChange={(e) =>
                update({ keys: e.target.checked ? [...s.keys, i] : s.keys.filter((k) => k !== i) })
              }
            />
            <span>
              {i + 1}. {name}
            </span>
            <select
              aria-label={'Emparejar ' + labelsA[i]}
              value={s.mapping[i]}
              onChange={(e) => mapColumn(i, Number(e.target.value))}
            >
              <option value="-1">Excluir</option>
              {b.info.columns.map((c, j) => (
                <option key={j} value={j}>
                  {j + 1}. {c.name}
                </option>
              ))}
            </select>
          </div>
        ))}
      </div>
      {filtered.length > 25 && (
        <div className="profiletools">
          <button type="button" className="btn" disabled={!page} onClick={() => setPage(page - 1)}>
            Anteriores
          </button>
          <span>
            {page + 1} de {Math.ceil(filtered.length / 25)}
          </span>
          <button
            type="button"
            className="btn"
            disabled={(page + 1) * 25 >= filtered.length}
            onClick={() => setPage(page + 1)}
          >
            Siguientes
          </button>
        </div>
      )}
    </div>
  )
}

export function diffSegments(
  before: string,
  after: string,
): { left: [string, boolean][]; right: [string, boolean][] } {
  const a = Array.from(before)
  const b = Array.from(after)
  let prefix = 0
  const maxPrefix = Math.min(a.length, b.length)
  while (prefix < maxPrefix && a[prefix] === b[prefix]) prefix++
  let suffix = 0
  const maxSuffix = maxPrefix - prefix
  while (suffix < maxSuffix && a[a.length - 1 - suffix] === b[b.length - 1 - suffix]) suffix++
  const build = (chars: string[]): [string, boolean][] => {
    const out: [string, boolean][] = []
    if (prefix > 0) out.push([chars.slice(0, prefix).join(''), false])
    const midEnd = chars.length - suffix
    if (midEnd > prefix) out.push([chars.slice(prefix, midEnd).join(''), true])
    if (suffix > 0) out.push([chars.slice(midEnd).join(''), false])
    return out
  }
  return { left: build(a), right: build(b) }
}

export function ComparedRow({
  labelsA,
  labelsB,
  row,
  a,
  b,
  result,
  onJump,
}: {
  labelsA: string[]
  labelsB: string[]
  row: DiffRow
  a: Doc
  b: Doc
  result: DiffResult
  onJump?: (docId: number, rowZeroBased: number) => void
}) {
  const [full, setFull] = useState<[string[], string[]]>()
  const [error, setError] = useState('')
  const [open, setOpen] = useState(false)
  const changed = new Set(row.changes.map((c) => c.columnA))
  const values =
    full && open
      ? result.columnPairs.map(([i, j]) => ({
          column: a.info.columns[i].name,
          columnA: i + 1,
          columnB: j + 1,
          before: full[0][i] ?? '',
          after: full[1][j] ?? '',
        }))
      : row.changes
  const fetchRow = (doc: Doc, row: number | null) =>
    row === null
      ? Promise.resolve([] as string[])
      : request<string[]>('row_values', { id: doc.id, row: row - 1 })
  async function toggle() {
    if (!open && !full) {
      try {
        setFull(await Promise.all([fetchRow(a, row.rowA), fetchRow(b, row.rowB)]))
      } catch (e) {
        setError(String(e))
        return
      }
    }
    setOpen(!open)
  }
  return (
    <tr>
      <td className="diffkey">
        <span className={'diffbadge ' + row.kind}>
          {row.kind === 'added' ? 'Añadida' : row.kind === 'removed' ? 'Eliminada' : 'Modificada'}
        </span>
        <div>{row.key}</div>
        <div className="diffpos">
          {row.rowA !== null ? (
            <button
              type="button"
              className="link rowjump"
              title="Ir a la fila en el archivo A"
              onClick={() => onJump?.(a.id, row.rowA! - 1)}
            >
              A {n(row.rowA)}
            </button>
          ) : (
            <span>A —</span>
          )}
          {' · '}
          {row.rowB !== null ? (
            <button
              type="button"
              className="link rowjump"
              title="Ir a la fila en el archivo B"
              onClick={() => onJump?.(b.id, row.rowB! - 1)}
            >
              B {n(row.rowB)}
            </button>
          ) : (
            <span>B —</span>
          )}
        </div>
        <button className="link" aria-expanded={open} onClick={() => void toggle()}>
          {open ? 'Solo cambios' : 'Ver fila'}
        </button>
        {error && <div role="alert">{error}</div>}
      </td>
      <td className="diffpair" colSpan={2}>
        {values.map((c) => {
          const nameB = labelsB[c.columnB - 1]
          const highlight = changed.has(c.columnA)
          const inline = highlight && row.rowA !== null && row.rowB !== null && c.before !== '' && c.after !== ''
          const segs = inline ? diffSegments(c.before, c.after) : null
          return (
            <div className="pairline" key={c.columnA}>
              <div className={highlight && row.rowA ? 'oldvalue' : ''}>
                <small>{labelsA[c.columnA - 1]}</small>
                {row.rowA ? (
                  segs ? (
                    segs.left.map(([text, diff], idx) =>
                      diff ? (
                        <del className="diffdel" key={idx}>
                          {text}
                        </del>
                      ) : (
                        <span key={idx}>{text}</span>
                      ),
                    )
                  ) : (
                    c.before || '∅'
                  )
                ) : (
                  '—'
                )}
              </div>
              <div className={highlight && row.rowB ? 'newvalue' : ''}>
                <small>{nameB}</small>
                {row.rowB ? (
                  segs ? (
                    segs.right.map(([text, diff], idx) =>
                      diff ? (
                        <ins className="diffins" key={idx}>
                          {text}
                        </ins>
                      ) : (
                        <span key={idx}>{text}</span>
                      ),
                    )
                  ) : (
                    c.after || '∅'
                  )
                ) : (
                  '—'
                )}
              </div>
            </div>
          )
        })}
        {!values.length && '∅'}
      </td>
    </tr>
  )
}
