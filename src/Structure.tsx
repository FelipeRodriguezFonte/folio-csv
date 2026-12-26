import { useState } from 'react'
import { Columns3, Rows3, PencilLine, ClipboardPaste } from 'lucide-react'
import { Dialog, ColIcon } from './controls'
import { n, type Doc } from './model'

export type StructureAction =
  | { kind: 'add_row'; at: number; values?: string[] }
  | { kind: 'remove_row'; at: number }
  | { kind: 'add_column'; at: number; name?: string; initial?: string }
  | { kind: 'remove_column'; at: number }
  | { kind: 'edit_row'; at: number; values?: string[] }

export function StructureDialog({
  doc,
  action,
  submit,
  close,
}: {
  doc: Doc
  action: StructureAction
  submit: (operation: StructureAction) => Promise<void>
  close: () => void
}) {
  const column = action.kind === 'add_column'
  const editing = action.kind === 'edit_row'
  const { columns, status } = doc.info
  const [values, setValues] = useState(
    action.kind === 'edit_row' && action.values ? action.values : doc.info.defaults,
  )
  const [name, setName] = useState('')
  const [initial, setInitial] = useState('')
  const [at, setAt] = useState(action.at)
  const [problem, setProblem] = useState('')
  const [pending, setPending] = useState(false)
  const [search, setSearch] = useState('')
  const filtered = columns
    .map((c, i) => ({ ...c, i }))
    .filter((c) => c.name.toLowerCase().includes(search.trim().toLowerCase()))
  const title = column ? 'Añadir columna' : editing ? 'Editar fila ' + n(at + 1) : 'Añadir fila'
  function fill(i: number, fields: string[]) {
    if (i + fields.length > columns.length) {
      setProblem('El contenido supera el número de columnas disponibles.')
      return
    }
    const next = [...values]
    next.splice(i, fields.length, ...fields)
    setValues(next)
    setProblem('')
  }
  return (
    <Dialog
      wide={!column}
      title={title}
      icon={column ? <Columns3 /> : editing ? <PencilLine /> : <Rows3 />}
      close={() => {
        if (!pending) close()
      }}
    >
      <form
        onSubmit={async (e) => {
          e.preventDefault()
          if (pending) return
          if (column && !name.trim()) {
            setProblem('Escribe un nombre para la columna.')
            return
          }
          if (column && columns.some((c) => c.name.toLowerCase() === name.trim().toLowerCase())) {
            setProblem('Ya hay una columna con ese nombre.')
            return
          }
          setPending(true)
          try {
            await submit(
              column
                ? { kind: 'add_column', at, name: name.trim(), initial }
                : { kind: editing ? 'edit_row' : 'add_row', at, values },
            )
            close()
          } catch (e) {
            setPending(false)
            setProblem(String(e))
          }
        }}
      >
        <div className="modalcontent formstack">
          {column ? (
            <>
              <label>
                Nombre de la columna
                <input
                  data-initial
                  required
                  placeholder="Ej. Observaciones"
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value)
                    setProblem('')
                  }}
                />
              </label>
              <label>
                Posición
                <select value={at} onChange={(e) => setAt(Number(e.target.value))}>
                  <option value={columns.length}>Al final de la tabla</option>
                  {columns.map((c, i) => (
                    <option key={i} value={i}>
                      Antes de {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Valor inicial (opcional)
                <input
                  placeholder="Dejar en blanco"
                  value={initial}
                  onChange={(e) => setInitial(e.target.value)}
                />
              </label>
              <div className="hint">
                Se aplicará a las {n(status.total)} filas del archivo, incluidas las que quedan fuera del
                filtro.
                {doc.info.format.noHeader
                  ? ' Este archivo se exporta sin cabecera. El nombre solo se usará en Folio.'
                  : ''}
                {doc.query.search ? ' Al cambiar las columnas se restablecerá la búsqueda.' : ''}
              </div>
            </>
          ) : (
            <>
              <div className="rowtools">
                {!editing && (
                  <label>
                    Posición en el archivo
                    <input
                      type="number"
                      required
                      min={1}
                      max={status.total + 1}
                      value={Number.isFinite(at) ? at + 1 : ''}
                      onChange={(e) => setAt(e.target.valueAsNumber - 1)}
                    />
                  </label>
                )}
                <div className="hint">
                  {editing
                    ? 'Modifica los campos que necesites. Puedes deshacer los cambios juntos.'
                    : doc.sort || doc.query.groups.length || doc.query.search
                      ? 'La vista actual seguirá filtrando y ordenando la nueva fila.'
                      : 'Deja los campos vacíos para insertar una fila en blanco.'}
                </div>
                {columns.length > 8 && (
                  <input
                    type="search"
                    aria-label="Buscar campo"
                    placeholder="Buscar campo…"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                  />
                )}
              </div>
              <div className="fields">
                {filtered.map(({ name, kind, i }, j) => (
                  <label key={i}>
                    <span className="fieldname">
                      <ColIcon kind={kind} />
                      <span className="ellipsis">{name}</span>
                    </span>
                    <textarea
                      rows={values[i]?.includes('\n') ? 3 : 1}
                      aria-label={name}
                      data-initial={j === 0 ? '' : undefined}
                      value={values[i] ?? ''}
                      onChange={(e) => fill(i, [e.target.value])}
                      onPaste={(e) => {
                        const t = e.clipboardData.getData('text/plain').replace(/\r?\n$/, '')
                        if (t.includes('\t') && !/[\n\r]/.test(t)) {
                          e.preventDefault()
                          fill(i, t.split('\t'))
                        }
                      }}
                    />
                  </label>
                ))}
                {!filtered.length && <span className="hint">No hay campos con ese nombre.</span>}
              </div>
              <span className="hint pastehint">
                <ClipboardPaste /> Puedes pegar una fila con campos separados por tabuladores desde una hoja
                de cálculo.
              </span>
            </>
          )}
          {problem && (
            <div role="alert" className="formerror">
              {problem}
            </div>
          )}
        </div>
        <footer>
          <button type="button" className="btn" disabled={pending} onClick={close}>
            Cancelar
          </button>
          <button className="btn primary" disabled={pending}>
            {editing ? 'Guardar cambios' : title}
          </button>
        </footer>
      </form>
    </Dialog>
  )
}
