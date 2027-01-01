import { useState } from 'react'
import { n, type SqlTableInfo } from './model'

export function quoteIdent(name: string) {
  return '"' + name.replaceAll('"', '""') + '"'
}

function literal(value: string) {
  return "'" + value.replaceAll("'", "''") + "'"
}

// Only suggest a rewrite for a complete, unambiguous single-column filter.
// Never rewrite an identifier or a string in an arbitrary SQL expression.
export function filterSuggestion(sql: string, tables: SqlTableInfo[]) {
  const match =
    /^select\s+\*\s+from\s+"((?:[^"]|"")+)"\s*==?\s*(?:"((?:[^"]|"")*)"|'((?:[^']|'')*)')\s*;?$/i.exec(
      sql.trim(),
    )
  if (!match) return
  const column = match[1].replaceAll('""', '"')
  const sources = tables.filter((t) => t.columns.includes(column))
  if (sources.length !== 1) return
  const value = match[2] !== undefined ? match[2].replaceAll('""', '"') : match[3].replaceAll("''", "'")
  const table = sources[0]
  const index = table.columns.indexOf(column)
  if (index !== table.columns.lastIndexOf(column)) return
  return { table, index, value, query: buildQuery(table, column, 'eq', value) }
}

const operations = {
  eq: 'Es igual a',
  contains: 'Contiene texto',
  gt: 'Mayor que',
  lt: 'Menor que',
  empty: 'Está vacío',
  count: 'Contar por valor',
  desc: 'Ordenar de mayor a menor',
  asc: 'Ordenar de menor a mayor',
}

type Operation = keyof typeof operations

function buildQuery(table: SqlTableInfo, column: string, op: Operation, value: string) {
  const from = quoteIdent(table.alias)
  const field = quoteIdent(column)
  const rows = `SELECT * FROM ${from}`
  switch (op) {
    case 'count':
      return `SELECT ${field}, COUNT(*) AS total FROM ${from} GROUP BY ${field} ORDER BY 2 DESC`
    case 'desc':
    case 'asc':
      return `${rows} ORDER BY ${field} ${op.toUpperCase()}`
    case 'empty':
      return `${rows} WHERE ${field} IS NULL`
    case 'contains': {
      const pattern = value.replace(/[!%_]/g, '!$&')
      return `${rows} WHERE ${field} ILIKE ${literal('%' + pattern + '%')} ESCAPE '!'`
    }
    default: {
      const operator = { eq: '=', gt: '>', lt: '<' }[op]
      return `${rows} WHERE ${field} ${operator} ${literal(value)}`
    }
  }
}

export type TableFilter = (column: number, value: string) => void

export function TableLimit({
  table,
  column,
  value,
  onFilter,
  busy,
}: {
  table: SqlTableInfo
  column: number
  value?: string
  onFilter?: TableFilter
  busy: boolean
}) {
  if (table.rows <= table.rowLimit) return null
  return (
    <div className="replacechecks">
      <span>
        SQL admite hasta {n(table.rowLimit)} filas por tabla, incluso con LIMIT.{' '}
        {onFilter && value
          ? 'Puedes añadir un filtro exacto a la vista actual.'
          : 'Usa Filtros en la tabla o guarda una vista más pequeña y ábrela en otra pestaña.'}
      </span>
      {onFilter && value && (
        <button type="button" className="btn primary" disabled={busy} onClick={() => onFilter(column, value)}>
          Filtrar en la tabla
        </button>
      )}
    </div>
  )
}

export function SqlHelp({
  tables,
  busy,
  apply,
  activeId,
  onFilter,
}: {
  activeId: number
  onFilter: TableFilter
  tables: SqlTableInfo[]
  busy: boolean
  apply: (query: string) => void
}) {
  const [tableIndex, setTableIndex] = useState(0)
  const [columnIndex, setColumnIndex] = useState(0)
  const [op, setOp] = useState<Operation>('eq')
  const [value, setValue] = useState('')
  const table = tables[tableIndex] ?? tables[0]
  const column = table.columns[columnIndex]
  const needsValue = ['eq', 'contains', 'gt', 'lt'].includes(op)
  const query =
    column !== undefined && (!needsValue || value.length > 0) ? buildQuery(table, column, op, value) : ''

  return (
    <section className="sqlhelp" aria-label="Crear una consulta">
      <div className="sqlbar">
        <label>
          Tabla
          <select
            aria-label="Tabla"
            value={tableIndex}
            onChange={(e) => {
              setTableIndex(Number(e.target.value))
              setColumnIndex(0)
              setValue('')
            }}
          >
            {tables.map((t, i) => (
              <option key={t.id} value={i}>
                {t.alias} · {t.name}
              </option>
            ))}
          </select>
        </label>
        <label>
          Columna
          <select
            aria-label="Columna"
            value={columnIndex}
            onChange={(e) => setColumnIndex(Number(e.target.value))}
          >
            {table.columns.map((name, i) => (
              <option key={i} value={i}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <label>
          Operación
          <select aria-label="Operación" value={op} onChange={(e) => setOp(e.target.value as Operation)}>
            {Object.entries(operations).map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {needsValue && (
          <label>
            Valor
            <input value={value} placeholder="Sin comillas" onChange={(e) => setValue(e.target.value)} />
          </label>
        )}
      </div>
      <div className="hint">
        {op === 'count' ? (
          <>
            <b>GROUP BY</b> reúne los valores iguales y <b>COUNT(*)</b> cuenta las filas de cada grupo.{' '}
            <b>ORDER BY 2 DESC</b> coloca primero los grupos más frecuentes.
          </>
        ) : op === 'desc' || op === 'asc' ? (
          <>
            <b>ORDER BY</b> ordena las filas por la columna elegida. <b>ASC</b> va de menor a mayor y{' '}
            <b>DESC</b> de mayor a menor.
          </>
        ) : (
          <>
            <b>SELECT *</b> muestra todas las columnas. <b>FROM</b> indica la tabla y <b>WHERE</b> filtra las
            filas.{' '}
            {op === 'empty' ? (
              <>
                Las celdas vacías del CSV se leen como <b>NULL</b>. Para buscarlas usa <b>IS NULL</b> en lugar de <code>= ''</code>.
              </>
            ) : op === 'contains' ? (
              <>
                <b>ILIKE</b> busca sin distinguir mayúsculas. Los signos <b>%</b> permiten texto antes y
                después.
              </>
            ) : (
              <>
                Usa comillas dobles para nombres como <code>{quoteIdent(column ?? 'cliente.ciudad')}</code> y
                simples para texto como <code>'Madrid'</code>.
              </>
            )}
          </>
        )}
      </div>
      {query && <code className="sqlpreview">{query}</code>}
      <TableLimit
        table={table}
        column={columnIndex}
        busy={busy}
        value={op === 'eq' && query ? value : undefined}
        onFilter={activeId === table.id ? onFilter : undefined}
      />
      <div className="replacechecks">
        <button type="button" className="btn" disabled={busy || !query} onClick={() => apply(query)}>
          Usar consulta
        </button>
        <span className="hint">Sustituye el texto del editor sin ejecutar la consulta.</span>
      </div>
    </section>
  )
}
