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
  Wand2,
  Pin,
  PinOff,
  ArrowLeft,
  ArrowRight,
  SearchX,
  X,
  Copy,
} from 'lucide-react'
import {
  type Doc,
  type Row,
  type Sort,
  type Prefs,
  type SelectionSummary,
  formatRowsAsJson,
  formatRowsAsMarkdown,
  formatRowsAsSql,
  getSorts,
  parseCellNumber,
  request,
  n,
} from './model'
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
  sort: (s: Sort[]) => void
  filter: (column: number) => void
  stats: (column: number) => void
  onTransform: (column: number) => void
  onCopied?: (message: string) => void
  onSummary: (summary: SelectionSummary | null) => void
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
  onTransform,
  onCopied,
  onSummary,
  patch,
  clear,
  report,
  position,
}: Props) {
  const { id, info, hidden, widths, order } = doc
  const sorts = getSorts(doc)
  const { count, revision } = info.status
  const rh = { compact: 31, normal: 40, wide: 49 }[density]
  const root = useRef<HTMLDivElement>(null)
  const [vp, setVp] = useState({ w: 0, h: 0, x: 0, y: 0, top: 0 })
  const [selected, select] = useState<Selection | null>(null)
  const [anchor, setAnchor] = useState<Point | null>(null)
  const dragging = useRef(false)
  const [dragCol, setDragCol] = useState<number | null>(null)
  const [dropTarget, setDropTarget] = useState<{ col: number; after: boolean } | null>(null)
  const [editor, setEditor] = useState<Editor | null>(null)
  const [menu, setMenu] = useState<{ col: number; x: number; y: number; row?: number } | null>(null)
  const [data, setData] = useState<Data | null>(null)
  const [message, setMessage] = useState('')
  const gutter = Math.max(54, String(n(info.status.total)).length * 7 + 16)
  const fullOrder = useMemo(() => {
    const valid = order.filter((i) => i >= 0 && i < info.columns.length)
    const seen = new Set(valid)
    const result = [...valid]
    for (let i = 0; i < info.columns.length; i++) {
      if (!seen.has(i)) result.push(i)
    }
    return result
  }, [order, info.columns.length])
  const { cols, width } = useMemo(() => {
    const omit = new Set(hidden)
    const shown = fullOrder
      .filter((i) => !omit.has(i))
      .map((i) => {
        const c = info.columns[i]
        return {
          ...c,
          i,
          w:
            widths[i] ??
            (info.path
              ? Math.max(c.width, c.kind === 'date' ? 126 : 0)
              : ([114, 126, 163, 120, 181, 125, 124, 134][info.columnKeys[i]] ?? c.width)),
          left: 0,
        }
      })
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
  }, [info.columns, info.columnKeys, info.path, fullOrder, hidden, widths, vp.w, gutter])
  const frozen = Math.min(doc.frozen ?? 0, Math.max(0, cols.length - 1))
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
  const visible = cols.filter(
    (c, j) => j < frozen || (c.left + c.w >= vp.x + gutter - 150 && c.left <= vp.x + vp.w + 150),
  )
  const from = visible.length ? Math.min(...visible.map((c) => c.i)) : 0
  const to = visible.length ? Math.max(...visible.map((c) => c.i)) + 1 : 0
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
  useEffect(() => {
    const stopDrag = () => {
      dragging.current = false
    }
    window.addEventListener('mouseup', stopDrag)
    return () => window.removeEventListener('mouseup', stopDrag)
  }, [])
  useLayoutEffect(() => {
    api.current = {
      resetSelection() {
        select(null)
        setAnchor(null)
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
        setAnchor(null)
        root.current?.focus({ preventScroll: true })
      },
    }
    return () => {
      api.current = null
    }
  })
  const getRow = (i: number) => (data?.rev === revision ? data.rows[i - data.base] : undefined)
  const range = useMemo(() => {
    if (!selected) return null
    const a = anchor ?? { index: selected.index, col: selected.col }
    const ciA = cols.findIndex((c) => c.i === a.col)
    const ciB = cols.findIndex((c) => c.i === selected.col)
    if (ciA < 0 || ciB < 0) return null
    return {
      r0: Math.min(a.index, selected.index),
      r1: Math.max(a.index, selected.index),
      c0: Math.min(ciA, ciB),
      c1: Math.max(ciA, ciB),
    }
  }, [selected, anchor, cols])
  const selectionSummary = useMemo<SelectionSummary | null>(() => {
    if (!range || !data || data.rev !== revision) return null
    const totalCells = (range.r1 - range.r0 + 1) * (range.c1 - range.c0 + 1)
    if (totalCells < 2) return null
    let nonEmpty = 0
    let numericCount = 0
    let sum = 0
    let partial = false
    const rowLimit = Math.min(range.r1, range.r0 + 499)
    if (rowLimit < range.r1) partial = true
    for (let r = range.r0; r <= rowLimit; r++) {
      const row = data.rows[r - data.base]
      if (!row) {
        partial = true
        continue
      }
      for (let cj = range.c0; cj <= range.c1; cj++) {
        const colIdx = cols[cj].i
        if (colIdx < data.from || colIdx >= data.to) {
          partial = true
          continue
        }
        const val = row.cells[colIdx - data.from] ?? ''
        if (val.length > 0) {
          nonEmpty++
          const num = parseCellNumber(val)
          if (num !== null) {
            numericCount++
            sum += num
          }
        }
      }
    }
    return {
      cells: totalCells,
      nonEmpty,
      numericCount,
      sum,
      avg: numericCount ? sum / numericCount : 0,
      partial,
    }
  }, [range, data, revision, cols])
  useEffect(() => {
    onSummary(selectionSummary)
  }, [selectionSummary])
  // Filtering or sorting can move a row after the user edits a cell.
  // Never leave destructive keyboard actions pointing at its replacement.
  useLayoutEffect(() => {
    if (!selected) return
    const row = getRow(selected.index)
    if (
      selected.index >= count ||
      !cols.some((c) => c.i === selected.col) ||
      (row && selected.id !== -1 && selected.id !== row.id)
    ) {
      select(null)
      setAnchor(null)
    } else if (row && selected.id === -1) select({ ...selected, id: row.id })
  }, [selected, data, revision, count, cols])
  function moveColumn(col: number, targetCol: number, after: boolean) {
    if (col === targetCol) return
    const next = fullOrder.filter((i) => i !== col)
    const idx = next.indexOf(targetCol)
    if (idx < 0) return
    next.splice(idx + (after ? 1 : 0), 0, col)
    patch({ order: next })
  }
  function shiftColumn(col: number, delta: -1 | 1) {
    const j = cols.findIndex((c) => c.i === col)
    const target = cols[j + delta]
    if (!target) return
    moveColumn(col, target.i, delta > 0)
  }
  function toggleSort(col: number, append: boolean, desc?: boolean) {
    const idx = sorts.findIndex((s) => s.column === col)
    if (!append) {
      sort([{ column: col, desc: desc ?? (idx >= 0 ? !sorts[idx].desc : false) }])
      return
    }
    if (idx >= 0) {
      const next = [...sorts]
      next[idx] = { column: col, desc: desc ?? !sorts[idx].desc }
      sort(next)
    } else {
      sort([...sorts, { column: col, desc: desc ?? false }])
    }
  }
  function move(index: number, col: number, extend = false) {
    const el = root.current!,
      c = cols.find((c) => c.i === col)
    if (!c || !count) return
    index = Math.max(0, Math.min(count - 1, index))
    if (index * rh < vp.y) scroll(index * rh)
    if ((index + 1) * rh > vp.y + h) scroll((index + 1) * rh - h)
    const colPos = cols.findIndex((x) => x.i === col)
    if (colPos >= frozen) {
      const frozenRight = frozen > 0 ? cols[frozen - 1].left + cols[frozen - 1].w : gutter
      if (c.left < el.scrollLeft + frozenRight) el.scrollLeft = Math.max(0, c.left - frozenRight)
      if (c.left + c.w > el.scrollLeft + vp.w) el.scrollLeft = c.left + c.w - vp.w
    }
    if (extend && selected && !anchor) setAnchor({ index: selected.index, col: selected.col })
    else if (!extend) setAnchor(null)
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
  async function copyFormatted(kind: 'json' | 'markdown' | 'sql', fallbackRowId: number) {
    try {
      let headers: string[]
      let outRows: string[][]
      const rangeSize = range ? (range.r1 - range.r0 + 1) * (range.c1 - range.c0 + 1) : 0
      if (range && rangeSize >= 2 && data && data.rev === revision) {
        const selCols = cols.slice(range.c0, range.c1 + 1)
        headers = selCols.map((c) => c.name)
        outRows = []
        const endRow = Math.min(range.r1, range.r0 + 499)
        for (let r = range.r0; r <= endRow; r++) {
          const row = getRow(r)
          if (!row) continue
          const vals: string[] = []
          for (const c of selCols) {
            if (row.truncated.includes(c.i) || c.i < data.from || c.i >= data.to) {
              vals.push(await request<string>('cell', { id, row: row.id, column: c.i }))
            } else {
              vals.push(row.cells[c.i - data.from] ?? '')
            }
          }
          outRows.push(vals)
        }
      } else {
        const raw = await request<string[]>('row_values', { id, row: fallbackRowId })
        headers = cols.map((c) => c.name)
        outRows = [cols.map((c) => raw[c.i] ?? '')]
      }
      const text =
        kind === 'json'
          ? formatRowsAsJson(headers, outRows)
          : kind === 'markdown'
            ? formatRowsAsMarkdown(headers, outRows)
            : formatRowsAsSql(info.name, headers, outRows)
      await navigator.clipboard.writeText(text)
      const label = kind === 'json' ? 'JSON' : kind === 'markdown' ? 'Markdown' : 'SQL INSERT'
      const countLabel = outRows.length === 1 ? 'Fila copiada' : `${n(outRows.length)} filas copiadas`
      onCopied?.(`${countLabel} como ${label}.`)
    } catch (e) {
      report(String(e))
    }
  }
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
            const col = c.i
            const ci = cols.findIndex((x) => x.i === col)
            const isFrozen = ci >= 0 && ci < frozen
            const isFreezeEdge = frozen > 0 && ci === frozen - 1
            const display = row.cells[col - data!.from] ?? ''
            const active = selected?.index === i && selected.col === col
            const inRange =
              !!range &&
              (range.r1 > range.r0 || range.c1 > range.c0) &&
              i >= range.r0 &&
              i <= range.r1 &&
              ci >= range.c0 &&
              ci <= range.c1
            const status = c.kind === 'status' ? stateColor[display.toLowerCase()] : undefined
            return (
              <div
                key={col}
                role="gridcell"
                aria-selected={active || inRange}
                style={{ width: c.w, left: c.left }}
                className={
                  'td ' +
                  c.kind +
                  (isFrozen ? ' frozen' : '') +
                  (isFreezeEdge ? ' freeze-edge' : '') +
                  (inRange ? ' inrange' : '') +
                  (active ? ' selected' : '') +
                  (row.changed.includes(col) ? ' changed' : '')
                }
                title={display.length > 18 ? display : undefined}
                onMouseDown={(e) => {
                  if (e.button === 0) {
                    e.preventDefault()
                    root.current?.focus({ preventScroll: true })
                    if (e.shiftKey && selected) {
                      if (!anchor) setAnchor({ index: selected.index, col: selected.col })
                      select({ index: i, col, id: row.id })
                    } else {
                      dragging.current = true
                      setAnchor({ index: i, col })
                      select({ index: i, col, id: row.id })
                    }
                  }
                }}
                onMouseEnter={() => {
                  if (dragging.current) {
                    select({ index: i, col, id: row.id })
                  }
                }}
                onContextMenu={(e) => {
                  e.preventDefault()
                  if (!inRange) {
                    setAnchor(null)
                    select({ index: i, col, id: row.id })
                  }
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
        if (!editor && selected && data) {
          if (range && (range.r1 > range.r0 || range.c1 > range.c0)) {
            const totalCells = (range.r1 - range.r0 + 1) * (range.c1 - range.c0 + 1)
            if (totalCells > 5000) {
              report('La selección supera las 5.000 celdas para copiar.')
              return
            }
            const lines: string[] = []
            for (let r = range.r0; r <= range.r1; r++) {
              const row = data.rows[r - data.base]
              if (!row) {
                report('Desplázate para cargar el rango completo antes de copiar.')
                return
              }
              const vals: string[] = []
              for (let cj = range.c0; cj <= range.c1; cj++) {
                const colIdx = cols[cj].i
                vals.push(
                  colIdx >= data.from && colIdx < data.to ? (row.cells[colIdx - data.from] ?? '') : '',
                )
              }
              lines.push(vals.join('\t'))
            }
            e.preventDefault()
            e.clipboardData.setData('text/plain', lines.join('\n'))
            return
          }
          const row = getRow(selected.index)
          if (row && selected.col >= data.from && selected.col < data.to) {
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
          setAnchor(null)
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
            move(index, cols[Math.max(0, Math.min(cols.length - 1, j))].i, e.shiftKey && e.key !== 'Tab')
            break
          case 'ArrowDown':
            move(index + 1, col, e.shiftKey)
            break
          case 'ArrowUp':
            move(index - 1, col, e.shiftKey)
            break
          case 'PageDown':
            move(index + Math.floor(h / rh), col, e.shiftKey)
            break
          case 'PageUp':
            move(index - Math.floor(h / rh), col, e.shiftKey)
            break
          case 'Home':
            move(0, col, e.shiftKey)
            break
          case 'End':
            move(count - 1, col, e.shiftKey)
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
        {visible.map((c) => {
          const ci = cols.findIndex((x) => x.i === c.i)
          const isFrozen = ci >= 0 && ci < frozen
          const isFreezeEdge = frozen > 0 && ci === frozen - 1
          const sortIdx = sorts.findIndex((s) => s.column === c.i)
          const sortEntry = sortIdx >= 0 ? sorts[sortIdx] : undefined
          const dropClass = dropTarget?.col === c.i ? (dropTarget.after ? ' drop-after' : ' drop-before') : ''
          return (
            <div
              role="columnheader"
              key={c.i}
              draggable
              onDragStart={(e) => {
                setDragCol(c.i)
                e.dataTransfer.effectAllowed = 'move'
              }}
              onDragEnd={() => {
                setDragCol(null)
                setDropTarget(null)
              }}
              onDragOver={(e) => {
                if (dragCol === null || dragCol === c.i) return
                e.preventDefault()
                const box = e.currentTarget.getBoundingClientRect()
                setDropTarget({ col: c.i, after: e.clientX > box.left + box.width / 2 })
              }}
              onDrop={(e) => {
                if (dragCol === null) return
                e.preventDefault()
                const box = e.currentTarget.getBoundingClientRect()
                moveColumn(dragCol, c.i, e.clientX > box.left + box.width / 2)
                setDragCol(null)
                setDropTarget(null)
              }}
              className={
                'th' +
                (sortEntry ? ' sorted' : '') +
                (isFrozen ? ' frozen' : '') +
                (isFreezeEdge ? ' freeze-edge' : '') +
                dropClass
              }
              style={{ width: c.w, left: c.left }}
            >
              <button
                onContextMenu={(e) => {
                  e.preventDefault()
                  const r = e.currentTarget.getBoundingClientRect()
                  setMenu({
                    col: c.i,
                    x: Math.min(window.innerWidth - 241, r.left),
                    y: Math.min(window.innerHeight - 420, r.bottom + 4),
                  })
                }}
                onClick={(e) => {
                  if (e.shiftKey && !busy && info.status.ready) {
                    toggleSort(c.i, true)
                    return
                  }
                  const r = e.currentTarget.getBoundingClientRect()
                  setMenu({
                    col: c.i,
                    x: Math.min(window.innerWidth - 241, r.left),
                    y: Math.min(window.innerHeight - 420, r.bottom + 4),
                  })
                }}
              >
                <ColIcon kind={c.kind} />
                <span className="ellipsis">{c.name}</span>
                {sortEntry ? (
                  <>
                    {sortEntry.desc ? <ArrowDown /> : <ArrowUp />}
                    {sorts.length > 1 && <span className="sortorder">{sortIdx + 1}</span>}
                  </>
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
                  window.addEventListener(
                    'pointerup',
                    () => window.removeEventListener('pointermove', move),
                    { once: true },
                  )
                }}
              />
            </div>
          )
        })}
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
              <button onClick={() => void copyFormatted('json', menu.row!)}>
                <Copy />
                Copiar como JSON
              </button>
              <button onClick={() => void copyFormatted('markdown', menu.row!)}>
                <Copy />
                Copiar como Markdown
              </button>
              <button onClick={() => void copyFormatted('sql', menu.row!)}>
                <Copy />
                Copiar como SQL INSERT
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
                onClick={() => toggleSort(menu.col, false, false)}
              >
                <ArrowDownAZ />
                Orden ascendente
              </button>
              <button disabled={busy || !info.status.ready} onClick={() => toggleSort(menu.col, false, true)}>
                <ArrowUpZA />
                Orden descendente
              </button>
              {sorts.length > 0 && !sorts.some((s) => s.column === menu.col) && (
                <button
                  disabled={busy || !info.status.ready}
                  onClick={() => toggleSort(menu.col, true, false)}
                >
                  <ArrowDownAZ />
                  Añadir al orden (asc)
                </button>
              )}
              {sorts.length > 0 && (
                <button disabled={busy || !info.status.ready} onClick={() => sort([])}>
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
              <button disabled={busy || !info.status.ready} onClick={() => onTransform(menu.col)}>
                <Wand2 />
                Transformar columna…
              </button>
              <button
                disabled={cols.length <= 1}
                onClick={() => patch({ frozen: cols.findIndex((c) => c.i === menu.col) + 1 })}
              >
                <Pin />
                Fijar hasta aquí
              </button>
              {frozen > 0 && (
                <button onClick={() => patch({ frozen: 0 })}>
                  <PinOff />
                  Desfijar columnas
                </button>
              )}
              <button
                disabled={cols.findIndex((c) => c.i === menu.col) <= 0}
                onClick={() => shiftColumn(menu.col, -1)}
              >
                <ArrowLeft />
                Mover a la izquierda
              </button>
              <button
                disabled={cols.findIndex((c) => c.i === menu.col) >= cols.length - 1}
                onClick={() => shiftColumn(menu.col, 1)}
              >
                <ArrowRight />
                Mover a la derecha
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
