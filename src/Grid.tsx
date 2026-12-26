import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react'
import {
  Columns3,
  Rows3,
  PencilLine,
  Trash2,
  Plus,
  Eraser,
  ArrowDown,
  ArrowUp,
  ArrowDownAZ,
  ArrowUpZA,
  ChevronDown,
  EyeOff,
  Filter,
  BarChart3,
  SearchX,
  X,
} from 'lucide-react'
import { type Doc, type Row, type Sort, type Prefs, request, n } from './model'
import type { StructureAction } from './Structure'
import { ColIcon } from './controls'

const HEAD = 39,
  CAP = 5_000_000,
  STEP = 32
const stateColor: Record<string, string> = {
  entregado: 'green',
  activo: 'green',
  completado: 'green',
  pagado: 'green',
  'en tránsito': 'blue',
  pendiente: 'amber',
  cancelado: 'red',
  rechazado: 'red',
  inactivo: 'grey',
}
export type GridApi = {
  go: (row: number) => void
  reveal: (index?: number, col?: number) => void
  resetSelection: () => void
}
type Point = { index: number; col: number }
type Props = {
  doc: Doc
  density: Prefs['density']
  api: RefObject<GridApi | null>
  busy: boolean
  manage: (action: StructureAction) => void
  editFields: (row: number, values: [number, string][]) => void
  edit: (row: number, col: number, value: string) => void
  sort: (s: Sort | null) => void
  filter: (column: number) => void
  stats: (column: number) => void
  patch: (p: Partial<Doc>) => void
  clear: () => void
  report: (error: string) => void
  position: (num: number) => void
}
type Selection = Point & { id: number }
type Editor = Selection & {
  value: string
  original: string
  left: number
  top: number
  width: number
  initial: boolean
}
type Data = { base: number; from: number; to: number; rev: number; rows: Row[] }
export function Grid({
  doc,
  density,
  api,
  busy,
  edit,
  manage,
  editFields,
  sort,
  filter,
  stats,
  patch,
  clear,
  report,
  position,
}: Props) {
  const { id, info, hidden, widths } = doc
  const { count, revision } = info.status
  const rh = { compact: 31, normal: 40, wide: 49 }[density]
  const root = useRef<HTMLDivElement>(null)
  const [vp, setVp] = useState({ w: 0, h: 0, x: 0, y: 0, top: 0 })
  const [selected, select] = useState<Selection | null>(null)
  const [editor, setEditor] = useState<Editor | null>(null)
  const [menu, setMenu] = useState<{ col: number; x: number; y: number; row?: number } | null>(null)
  const [data, setData] = useState<Data | null>(null)
  const [message, setMessage] = useState('')
  const gutter = Math.max(54, String(n(info.status.total)).length * 7 + 16)
  const { cols, width } = useMemo(() => {
    const omit = new Set(hidden)
    const shown = info.columns
      .map((c, i) => ({
        ...c,
        i,
        w:
          widths[i] ??
          (info.path
            ? Math.max(c.width, c.kind === 'date' ? 126 : 0)
            : ([114, 126, 163, 120, 181, 125, 124, 134][info.columnKeys[i]] ?? c.width)),
        left: 0,
      }))
      .filter((c) => !omit.has(c.i))
    const extra = Math.max(0, vp.w - shown.reduce((sum, c) => sum + c.w, gutter))
    let left = gutter
    shown.forEach((c, j) => {
      c.left = left
      c.w +=
        j === shown.length - 1
          ? extra - Math.floor(extra / shown.length) * j
          : Math.floor(extra / shown.length)
      left += c.w
    })
    return { cols: shown, width: left }
  }, [info.columns, info.columnKeys, info.path, hidden, widths, vp.w, gutter])
  const stageH = Math.min(CAP, count * rh)
  const h = Math.max(1, vp.h - HEAD)
  const maxY = Math.max(0, count * rh - h)
  const scale = Math.max(1, maxY / Math.max(1, stageH - h))
  const virtual = useRef({ top: 0, y: 0 })
  function refresh() {
    const el = root.current
    if (!el) return
    const top = el.scrollTop
    const y =
      scale > 1 && Math.abs(top - virtual.current.top) < 0.6
        ? Math.min(maxY, virtual.current.y)
        : Math.min(maxY, top * scale)
    virtual.current = { top, y }
    setVp({ w: el.clientWidth, h: el.clientHeight, x: el.scrollLeft, y, top })
  }
  function scroll(y: number) {
    const el = root.current!
    y = Math.min(maxY, Math.max(0, y))
    el.scrollTop = y / scale
    virtual.current = { top: el.scrollTop, y }
    refresh()
  }
  useLayoutEffect(() => {
    const el = root.current!
    const observer = new ResizeObserver(() => refresh())
    observer.observe(el)
    refresh()
    const wheel = (e: WheelEvent) => {
      if (scale <= 1 || !e.deltaY || e.ctrlKey || e.shiftKey) return
      e.preventDefault()
      el.scrollLeft += e.deltaX
      scroll(virtual.current.y + e.deltaY * (e.deltaMode === 1 ? rh : e.deltaMode === 2 ? h : 1))
    }
    el.addEventListener('wheel', wheel, { passive: false })
    return () => {
      observer.disconnect()
      el.removeEventListener('wheel', wheel)
    }
  }, [scale, maxY, rh])
  const first = Math.min(Math.max(0, count - 1), Math.floor(vp.y / rh))
  const base = Math.max(0, Math.floor(first / STEP) * STEP - 16)
  const limit = Math.min(256, Math.ceil(h / rh) + 2 * STEP)
  const visible = cols.filter((c) => c.left + c.w >= vp.x + gutter - 150 && c.left <= vp.x + vp.w + 150)
  const from = visible[0]?.i ?? 0,
    to = (visible.at(-1)?.i ?? 0) + 1
  const available = Math.max(0, Math.min(limit, count - base))
  useEffect(() => {
    if (!available || !visible.length) return
    let stale = false
    request<Row[]>('page', { id, start: base, limit: available, from, to })
      .then((rows) => {
        if (!stale) {
          setData({ base, from, to, rev: revision, rows })
          setMessage('')
        }
      })
      .catch((e) => {
        if (!stale) setMessage(String(e))
      })
    return () => {
      stale = true
    }
  }, [id, revision, base, available, from, to])
  useEffect(() => {
    position(count ? first + 1 : 0)
  }, [first, count])
  useEffect(() => {
    if (menu) {
      const hide = () => setMenu(null)
      window.addEventListener('pointerdown', hide)
      return () => window.removeEventListener('pointerdown', hide)
    }
  }, [menu])
  useLayoutEffect(() => {
    api.current = {
      resetSelection() {
        select(null)
        setMenu(null)
      },
      reveal(index, col) {
        const column = col ?? cols[0]?.i
        if (column === undefined) return
        if (!count) {
          const c = cols.find((c) => c.i === column)
          if (c && root.current) root.current.scrollLeft = Math.max(0, c.left - gutter)
          return
        }
        move(index ?? first, column)
      },
      go(index) {
        scroll(index * rh)
        select(null)
        root.current?.focus({ preventScroll: true })
      },
    }
    return () => {
      api.current = null
    }
  })
  const getRow = (i: number) => (data?.rev === revision ? data.rows[i - data.base] : undefined)
  // Filtering or sorting can move a row after the user edits a cell.
  // Never leave destructive keyboard actions pointing at its replacement.
  useLayoutEffect(() => {
    if (!selected) return
    const row = getRow(selected.index)
    if (
      selected.index >= count ||
      !cols.some((c) => c.i === selected.col) ||
      (row && selected.id !== -1 && selected.id !== row.id)
    )
      select(null)
    else if (row && selected.id === -1) select({ ...selected, id: row.id })
  }, [selected, data, revision, count, cols])
  function move(index: number, col: number) {
    const el = root.current!,
      c = cols.find((c) => c.i === col)
    if (!c || !count) return
    index = Math.max(0, Math.min(count - 1, index))
    if (index * rh < vp.y) scroll(index * rh)
    if ((index + 1) * rh > vp.y + h) scroll((index + 1) * rh - h)
    if (c.left < el.scrollLeft + gutter) el.scrollLeft = c.left - gutter
    if (c.left + c.w > el.scrollLeft + vp.w) el.scrollLeft = c.left + c.w - vp.w
    select({ index, col, id: getRow(index)?.id ?? -1 })
    el.focus({ preventScroll: true })
  }
  function rowMenu(row: Row, x: number, y: number, col = -1) {
    if (busy || !info.status.ready) return
    setMenu({
      row: row.id,
      col,
      x: Math.max(6, Math.min(window.innerWidth - 236, x)),
      y: Math.max(6, Math.min(window.innerHeight - (col < 0 ? 202 : 241), y)),
    })
  }
  const editing = useRef(false)
  const full = (row: Row, col: number) =>
    row.truncated.includes(col)
      ? request<string>('cell', { id, row: row.id, column: col })
      : Promise.resolve(row.cells[col - data!.from] ?? '')
  async function begin(index: number, col: number, replace?: string) {
    const row = getRow(index),
      c = cols.find((c) => c.i === col)
    if (!row || !c || busy || !data || col < data.from || col >= data.to) return
    const rect = root.current!.getBoundingClientRect()
    const width = Math.min(Math.max(c.w, 215), window.innerWidth - 22)
    const left = Math.max(
      rect.left + gutter,
      Math.min(rect.left + c.left - vp.x, window.innerWidth - width - 10),
    )
    const top = Math.max(
      rect.top + HEAD,
      Math.min(rect.top + HEAD + index * rh - vp.y, window.innerHeight - 110),
    )
    try {
      const original = await full(row, col)
      editing.current = true
      setEditor({
        index,
        col,
        id: row.id,
        value: replace ?? original,
        original,
        left,
        top,
        width,
        initial: replace === undefined,
      })
    } catch (e) {
      report(String(e))
    }
  }
  function finish(save: boolean) {
    if (!editor || !editing.current) return
    editing.current = false
    setEditor(null)
    if (save && editor.value !== editor.original) edit(editor.id, editor.col, editor.value)
  }
  const adjust = (col: number, w: number) =>
    patch({ widths: { ...widths, [col]: Math.min(850, Math.max(82, w)) } })
  const top = Math.max(0, first - 3),
    end = Math.min(count, first + Math.ceil(h / rh) + 4)
  const rowViews = []
  for (let i = top; i < end; i++) {
    const row = getRow(i)
    rowViews.push(
      <div key={i} role="row" className="tr" style={{ width, top: vp.top + i * rh - vp.y, height: rh }}>
        <div
          className={'index sticky' + (selected?.index === i ? ' sel' : '')}
          style={{ width: gutter }}
          role="rowheader"
        >
          {row && (
            <button
              className={'rowactions' + (row.added ? ' newrow' : '')}
              aria-label={'Opciones de fila ' + n(row.id + 1)}
              title={'Fila ' + n(row.id + 1) + ' · Editar, insertar o eliminar'}
              disabled={busy || !info.status.ready}
              onClick={(e) => {
                const box = e.currentTarget.getBoundingClientRect()
                rowMenu(row, box.right - 5, box.top)
              }}
              onContextMenu={(e) => {
                e.preventDefault()
                rowMenu(row, e.clientX, e.clientY)
              }}
            >
              {n(row.id + 1)}
              <ChevronDown />
            </button>
          )}
        </div>
        {row &&
          visible.map((c) => {
            const col = c.i,
              display = row.cells[col - data!.from] ?? ''
            const active = selected?.index === i && selected.col === col
            const status = c.kind === 'status' ? stateColor[display.toLowerCase()] : undefined
            return (
              <div
                key={col}
                role="gridcell"
                aria-selected={active}
                style={{ width: c.w, left: c.left }}
                className={
                  'td ' + c.kind + (active ? ' selected' : '') + (row.changed.includes(col) ? ' changed' : '')
                }
                title={display.length > 18 ? display : undefined}
                onMouseDown={(e) => {
                  if (e.button === 0) {
                    e.preventDefault()
                    root.current?.focus({ preventScroll: true })
                    select({ index: i, col, id: row.id })
                  }
                }}
                onContextMenu={(e) => {
                  e.preventDefault()
                  select({ index: i, col, id: row.id })
                  rowMenu(row, e.clientX, e.clientY, col)
                }}
                onDoubleClick={() => begin(i, col)}
              >
                {status ? (
                  <span className={'badge ' + status}>{display}</span>
                ) : (
                  <span className="ellipsis">
                    {display}
                    {row.truncated.includes(col) ? '…' : ''}
                  </span>
                )}
              </div>
            )
          })}
      </div>,
    )
  }
  return (
    <div
      ref={root}
      tabIndex={0}
      role="grid"
      aria-label="Datos del archivo"
      aria-rowcount={count}
      aria-colcount={cols.length}
      className="grid"
      onScroll={() => {
        refresh()
        if (editor) finish(true)
        if (menu) setMenu(null)
      }}
      onPaste={(e) => {
        if (!editor && selected && !busy) {
          const row = getRow(selected.index)
          if (row) {
            e.preventDefault()
            const raw = e.clipboardData.getData('text/plain')
            const line = raw.replace(/\r?\n$/, '')
            if (line.includes('\t') && !/[\n\r]/.test(line)) {
              const fields = line.split('\t')
              const offset = cols.findIndex((c) => c.i === selected.col)
              if (offset < 0 || offset + fields.length > cols.length)
                report('El contenido supera el número de columnas visibles.')
              else
                editFields(
                  row.id,
                  fields.map((value, i) => [cols[offset + i].i, value]),
                )
            } else edit(row.id, selected.col, raw)
          }
        }
      }}
      onCopy={(e) => {
        if (!editor && selected) {
          const row = getRow(selected.index)
          if (row && data && selected.col >= data.from && selected.col < data.to) {
            e.preventDefault()
            if (row.truncated.includes(selected.col)) {
              const load = full(row, selected.col)
              if (typeof ClipboardItem !== 'undefined' && navigator.clipboard?.write) {
                navigator.clipboard
                  .write([
                    new ClipboardItem({
                      'text/plain': load.then((v) => new Blob([v], { type: 'text/plain' })),
                    }),
                  ])
                  .catch(() =>
                    load
                      .then((v) => navigator.clipboard.writeText(v))
                      .catch(() => report('Abre la celda para copiar el texto completo.')),
                  )
              } else {
                load
                  .then((v) => navigator.clipboard.writeText(v))
                  .catch(() => report('Abre la celda para copiar el texto completo.'))
              }
            } else e.clipboardData.setData('text/plain', row.cells[selected.col - data.from])
          }
        }
      }}
      onKeyDown={(e) => {
        if (editor || e.target !== root.current) return
        if (e.key === 'Escape') {
          select(null)
          setMenu(null)
          return
        }
        if (!cols.length || !count) return
        const { index, col } = selected ?? { index: first, col: cols[0].i }
        let j = Math.max(
          0,
          cols.findIndex((c) => c.i === col),
        )
        if (e.metaKey || e.ctrlKey || e.altKey) return
        if (e.key === 'Enter' || e.key === 'F2') {
          e.preventDefault()
          begin(index, col)
          return
        }
        switch (e.key) {
          case 'ArrowLeft':
          case 'ArrowRight':
          case 'Tab':
            j += e.key === 'ArrowLeft' || (e.key === 'Tab' && e.shiftKey) ? -1 : 1
            move(index, cols[Math.max(0, Math.min(cols.length - 1, j))].i)
            break
          case 'ArrowDown':
            move(index + 1, col)
            break
          case 'ArrowUp':
            move(index - 1, col)
            break
          case 'PageDown':
            move(index + Math.floor(h / rh), col)
            break
          case 'PageUp':
            move(index - Math.floor(h / rh), col)
            break
          case 'Home':
            move(0, col)
            break
          case 'End':
            move(count - 1, col)
            break
          case 'Backspace':
          case 'Delete':
            if (selected && !busy && !e.repeat) {
              const row = getRow(index)
              if (row) edit(row.id, col, '')
            }
            break
          default:
            if (selected && e.key.length === 1) begin(index, col, e.key)
            else return
        }
        e.preventDefault()
      }}
    >
      <div role="row" className="thead" style={{ width, height: HEAD }}>
        <div style={{ width: gutter }} className="index sticky">
          #
        </div>
        {visible.map((c) => (
          <div
            role="columnheader"
            key={c.i}
            className={'th' + (doc.sort?.column === c.i ? ' sorted' : '')}
            style={{ width: c.w, left: c.left }}
          >
            <button
              onContextMenu={(e) => {
                e.preventDefault()
                e.currentTarget.click()
              }}
              onClick={(e) => {
                const r = e.currentTarget.getBoundingClientRect()
                setMenu({
                  col: c.i,
                  x: Math.min(window.innerWidth - 241, r.left),
                  y: Math.min(window.innerHeight - 336, r.bottom + 4),
                })
              }}
            >
              <ColIcon kind={c.kind} />
              <span className="ellipsis">{c.name}</span>
              {doc.sort?.column === c.i ? (
                doc.sort.desc ? (
                  <ArrowDown />
                ) : (
                  <ArrowUp />
                )
              ) : (
                <ChevronDown className="chev" />
              )}
            </button>
            <span
              className="resize"
              title="Arrastra para cambiar el ancho"
              onDoubleClick={() => adjust(c.i, c.width)}
              onPointerDown={(e) => {
                const x = e.clientX
                const move = (ev: PointerEvent) => adjust(c.i, c.w + ev.clientX - x)
                window.addEventListener('pointermove', move)
                window.addEventListener('pointerup', () => window.removeEventListener('pointermove', move), {
                  once: true,
                })
              }}
            />
          </div>
        ))}
      </div>
      <div className="stage" style={{ height: stageH, width }}>
        {rowViews}
      </div>
      {message ? (
        <div className="noresult">{message}</div>
      ) : (
        !count && (
          <div className="noresult">
            <SearchX />
            <b>{info.status.total ? 'Sin coincidencias' : 'No hay filas de datos'}</b>
            {!info.status.total && (
              <button
                className="btn"
                disabled={busy || !info.status.ready}
                onClick={() => manage({ kind: 'add_row', at: 0 })}
              >
                <Plus />
                Añadir fila
              </button>
            )}
            {!!info.status.total && (
              <button className="btn" onClick={clear}>
                Limpiar búsqueda y filtros
              </button>
            )}
          </div>
        )
      )}
      {editor && (
        <textarea
          aria-label="Editar celda"
          ref={(el) => {
            if (el && document.activeElement !== el) {
              el.focus({ preventScroll: true })
              if (editor.initial) el.select()
              else el.setSelectionRange(el.value.length, el.value.length)
            }
          }}
          className="editor"
          style={{
            left: editor.left,
            top: editor.top,
            width: editor.width,
            height: editor.value.length > 60 || editor.value.includes('\n') ? 96 : rh + 4,
          }}
          value={editor.value}
          onChange={(e) => setEditor({ ...editor, value: e.target.value })}
          onBlur={() => finish(true)}
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault()
              finish(false)
              root.current?.focus({ preventScroll: true })
            } else if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Tab') {
              e.preventDefault()
              finish(true)
              const j = cols.findIndex((c) => c.i === editor.col)
              move(
                editor.index + (e.key === 'Enter' ? 1 : 0),
                e.key === 'Tab' ? (cols[j + (e.shiftKey ? -1 : 1)]?.i ?? editor.col) : editor.col,
              )
            }
          }}
        />
      )}
      {menu && (
        <div
          className="popup gridmenu"
          style={{ left: menu.x, top: menu.y }}
          onPointerDown={(e) => e.stopPropagation()}
          onClick={() => setMenu(null)}
        >
          {menu.row !== undefined ? (
            <>
              <div className="pophead">Fila {n(menu.row + 1)}</div>
              <button onClick={() => manage({ kind: 'edit_row', at: menu.row! })}>
                <PencilLine />
                Editar fila
              </button>
              {menu.col >= 0 && (
                <button onClick={() => edit(menu.row!, menu.col, '')}>
                  <Eraser />
                  Vaciar celda
                </button>
              )}
              <button onClick={() => manage({ kind: 'add_row', at: menu.row! })}>
                <Rows3 />
                Insertar fila encima
              </button>
              <button onClick={() => manage({ kind: 'add_row', at: menu.row! + 1 })}>
                <Rows3 />
                Insertar fila debajo
              </button>
              <hr />
              <button className="removeitem" onClick={() => manage({ kind: 'remove_row', at: menu.row! })}>
                <Trash2 />
                Eliminar fila
              </button>
            </>
          ) : (
            <>
              <button
                disabled={busy || !info.status.ready}
                onClick={() => sort({ column: menu.col, desc: false })}
              >
                <ArrowDownAZ />
                Orden ascendente
              </button>
              <button
                disabled={busy || !info.status.ready}
                onClick={() => sort({ column: menu.col, desc: true })}
              >
                <ArrowUpZA />
                Orden descendente
              </button>
              {doc.sort && (
                <button disabled={busy || !info.status.ready} onClick={() => sort(null)}>
                  <X />
                  Quitar orden
                </button>
              )}
              <hr />
              <button disabled={busy || !info.status.ready} onClick={() => filter(menu.col)}>
                <Filter />
                Filtrar por esta columna
              </button>
              <button disabled={busy || !info.status.ready} onClick={() => stats(menu.col)}>
                <BarChart3 />
                Estadísticas de columna
              </button>
              <button disabled={cols.length === 1} onClick={() => patch({ hidden: [...hidden, menu.col] })}>
                <EyeOff />
                Ocultar columna
              </button>
              <hr />
              <button
                disabled={busy || !info.status.ready}
                onClick={() => manage({ kind: 'add_column', at: menu.col })}
              >
                <Columns3 />
                Insertar a la izquierda
              </button>
              <button
                disabled={busy || !info.status.ready}
                onClick={() => manage({ kind: 'add_column', at: menu.col + 1 })}
              >
                <Columns3 />
                Insertar a la derecha
              </button>
              <button
                className="removeitem"
                disabled={busy || !info.status.ready || info.columns.length === 1}
                onClick={() => manage({ kind: 'remove_column', at: menu.col })}
              >
                <Trash2 />
                Eliminar columna
              </button>
            </>
          )}
        </div>
      )}
    </div>
  )
}
