import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, BarChart3 } from 'lucide-react'
import { Dialog } from './controls'
import { formatDecimal, formatExactNumber } from './numberFormat'
import {
  type ChartData,
  type ChartKind,
  type ChartPoint,
  type Doc,
  type PivotAgg,
  type PivotRequest,
  type PivotResult,
  type PivotSort,
  n,
  request,
  tsvLine,
} from './model'

type Tab = 'pivot' | 'chart'

const aggLabels: Record<PivotAgg, string> = {
  count: 'Recuento',
  count_non_empty: 'No vacíos',
  sum: 'Suma',
  avg: 'Promedio',
  min: 'Mínimo',
  max: 'Máximo',
}

const palette = [
  '#087f69',
  '#3b82f6',
  '#f59e0b',
  '#ef4444',
  '#8b5cf6',
  '#06b6d4',
  '#ec4899',
  '#84cc16',
  '#f97316',
  '#64748b',
]

function fmtNum(v: number | null): string {
  return formatDecimal(v)
}

function shortLabel(s: string, max = 14): string {
  return s.length > max ? s.slice(0, max - 1) + '…' : s
}

// Scale both ends before subtracting if the full range exceeds Number.MAX_VALUE.
function axisPosition(value: number, min: number, max: number) {
  if (min === max) return 0.5
  const scale = Number.isFinite(max - min) ? 1 : 2
  return (value / scale - min / scale) / (max / scale - min / scale)
}

function ChartSvg({
  data,
  svgRef,
  onSelectCategory,
}: {
  data: ChartData
  svgRef: React.RefObject<SVGSVGElement | null>
  onSelectCategory?: (label: string) => void
}) {
  const w = 720
  const h = 320
  const padL = 62
  const padR = 24
  const padT = 24
  const padB = 64
  const innerW = w - padL - padR
  const innerH = h - padT - padB

  if (!data.series.length) {
    return <div className="hint">Sin datos para mostrar.</div>
  }

  if (data.kind === 'pie') {
    const positive = data.series.filter((p) => p.value > 0)
    if (positive.length === 0) {
      return (
        <div className="hint">
          El gráfico circular requiere valores positivos. Cambia a gráfico de barras para mostrar valores negativos o cero.
        </div>
      )
    }
    const hasNegatives = data.series.some((p) => p.value < 0)
    const scale = Math.max(...positive.map((p) => p.value))
    const total = positive.reduce((acc, p) => acc + p.value / scale, 0) || 1
    const cx = 190
    const cy = 160
    const r = 115
    let angle = -Math.PI / 2
    const slices = positive.map((pt, i) => {
      const frac = pt.value / scale / total
      const start = angle
      const end = angle + frac * Math.PI * 2
      angle = end
      const large = frac > 0.5 ? 1 : 0
      const x1 = cx + r * Math.cos(start)
      const y1 = cy + r * Math.sin(start)
      const x2 = cx + r * Math.cos(end)
      const y2 = cy + r * Math.sin(end)
      const d =
        frac >= 0.9999
          ? `M ${cx} ${cy - r} A ${r} ${r} 0 1 1 ${cx - 0.01} ${cy - r} Z`
          : `M ${cx} ${cy} L ${x1} ${y1} A ${r} ${r} 0 ${large} 1 ${x2} ${y2} Z`
      return { pt, frac, d, color: palette[i % palette.length] }
    })
    return (
      <div className="chartwrap">
        {hasNegatives && (
          <div className="hint">
            Los valores negativos se omiten en el gráfico circular. Cambia a gráfico de barras para verlos.
          </div>
        )}
        <svg
          ref={svgRef}
          className="chartsvg"
          xmlns="http://www.w3.org/2000/svg"
          viewBox={`0 0 ${w} ${h}`}
          role="img"
          aria-label={`Gráfico de sectores de ${data.xLabel}`}
        >
          <rect x="0" y="0" width={w} height={h} fill="#ffffff" />
          {slices.map(({ pt, frac, d, color }, i) => (
            <path
              key={i}
              d={d}
              fill={color}
              stroke="#ffffff"
              strokeWidth="1.5"
              style={{ cursor: onSelectCategory && !pt.grouped ? 'pointer' : 'default' }}
              onClick={() => {
                if (onSelectCategory && !pt.grouped) onSelectCategory(pt.label)
              }}
            >
              <title>{`${pt.label || '∅'}: ${fmtNum(pt.value)} (${(frac * 100).toFixed(1)}%)`}</title>
            </path>
          ))}
          {slices.slice(0, 10).map(({ pt, frac, color }, i) => (
            <g key={i} transform={`translate(345, ${32 + i * 24})`}>
              <rect width="12" height="12" rx="2" fill={color} />
              <text x="18" y="10" fontSize="12" fill="#1e293b" fontFamily="sans-serif">
                {`${shortLabel(pt.label || '∅', 26)} — ${fmtNum(pt.value)} (${(frac * 100).toFixed(1)}%)`}
              </text>
            </g>
          ))}
          {slices.length > 10 && (
            <text x="363" y={32 + 10 * 24 + 10} fontSize="11" fill="#64748b" fontFamily="sans-serif">
              {`+${slices.length - 10} categorías más`}
            </text>
          )}
        </svg>
      </div>
    )
  }

  if (data.kind === 'scatter') {
    const valid = data.series.filter(
      (p): p is ChartPoint & { x: number; y: number } =>
        typeof p.x === 'number' && Number.isFinite(p.x) && typeof p.y === 'number' && Number.isFinite(p.y),
    )
    if (!valid.length) return <div className="hint">Sin puntos finitos para mostrar.</div>
    const xs = valid.map((p) => p.x)
    const ys = valid.map((p) => p.y)
    const minX = Math.min(...xs)
    const maxX = Math.max(...xs)
    const minY = Math.min(...ys)
    const maxY = Math.max(...ys)
    const degX = maxX === minX
    const degY = maxY === minY
    const sx = (v: number) => padL + axisPosition(v, minX, maxX) * innerW
    const sy = (v: number) => padT + innerH - axisPosition(v, minY, maxY) * innerH
    return (
      <div className="chartwrap">
        <svg
          ref={svgRef}
          className="chartsvg"
          xmlns="http://www.w3.org/2000/svg"
          viewBox={`0 0 ${w} ${h}`}
          role="img"
          aria-label={`Gráfico de dispersión ${data.xLabel} vs ${data.yLabel}`}
        >
          <rect x="0" y="0" width={w} height={h} fill="#ffffff" />
          <line x1={padL} y1={padT} x2={padL} y2={padT + innerH} stroke="#94a3b8" />
          <line x1={padL} y1={padT + innerH} x2={padL + innerW} y2={padT + innerH} stroke="#94a3b8" />
          {valid.map((p, i) => (
            <circle key={i} cx={sx(p.x)} cy={sy(p.y)} r="3.5" fill="#087f69" fillOpacity="0.72">
              <title>{`${data.xLabel}: ${p.x}, ${data.yLabel}: ${p.y}`}</title>
            </circle>
          ))}
          <text x={padL - 8} y={padT + 6} fontSize="11" fill="#475569" textAnchor="end" fontFamily="sans-serif">
            {fmtNum(maxY)}
          </text>
          {!degY && (
            <text x={padL - 8} y={padT + innerH} fontSize="11" fill="#475569" textAnchor="end" fontFamily="sans-serif">
              {fmtNum(minY)}
            </text>
          )}
          <text x={padL} y={padT + innerH + 18} fontSize="11" fill="#475569" fontFamily="sans-serif">
            {fmtNum(minX)}
          </text>
          {!degX && (
            <text x={padL + innerW} y={padT + innerH + 18} fontSize="11" fill="#475569" textAnchor="end" fontFamily="sans-serif">
              {fmtNum(maxX)}
            </text>
          )}
          <text x={padL + innerW / 2} y={h - 14} fontSize="12" fill="#1e293b" textAnchor="middle" fontFamily="sans-serif">
            {data.xLabel}
          </text>
        </svg>
      </div>
    )
  }

  // bar / histogram / line
  const vals = data.series.map((p) => (Number.isFinite(p.value) ? p.value : 0))
  const minV = Math.min(0, ...vals)
  const maxV = Math.max(0, ...vals)
  const yOf = (v: number) => padT + innerH - axisPosition(v, minV, maxV) * innerH
  const zeroY = yOf(0)
  const stepX = innerW / data.series.length

  return (
    <div className="chartwrap">
      <svg
        ref={svgRef}
        className="chartsvg"
        xmlns="http://www.w3.org/2000/svg"
        viewBox={`0 0 ${w} ${h}`}
        role="img"
        aria-label={`Gráfico de ${data.xLabel}`}
      >
        <rect x="0" y="0" width={w} height={h} fill="#ffffff" />
        {[0, 0.25, 0.5, 0.75, 1].map((t) => {
          const val = (1 - t) * minV + t * maxV
          const y = yOf(val)
          return (
            <g key={t}>
              <line x1={padL} y1={y} x2={padL + innerW} y2={y} stroke="#e2e8f0" />
              <text x={padL - 8} y={y + 4} fontSize="11" fill="#475569" textAnchor="end" fontFamily="sans-serif">
                {fmtNum(val)}
              </text>
            </g>
          )
        })}
        <line x1={padL} y1={zeroY} x2={padL + innerW} y2={zeroY} stroke="#64748b" />
        {data.kind === 'line' ? (
          <>
            <polyline
              fill="none"
              stroke="#087f69"
              strokeWidth="2.2"
              points={data.series
                .map((p, i) => `${padL + stepX * (i + 0.5)},${yOf(p.value)}`)
                .join(' ')}
            />
            {data.series.map((p, i) => (
              <circle
                key={i}
                cx={padL + stepX * (i + 0.5)}
                cy={yOf(p.value)}
                r="3.5"
                fill="#087f69"
              >
                <title>{`${p.label || '∅'}: ${fmtNum(p.value)}`}</title>
              </circle>
            ))}
          </>
        ) : (
          data.series.map((p, i) => {
            const barW = Math.max(4, stepX * 0.72)
            const x = padL + stepX * i + (stepX - barW) / 2
            const yTop = Math.min(yOf(p.value), zeroY)
            const barH = Math.max(1, Math.abs(zeroY - yOf(p.value)))
            return (
              <rect
                key={i}
                x={x}
                y={yTop}
                width={barW}
                height={barH}
                rx="2"
                fill={p.value >= 0 ? '#087f69' : '#dc2626'}
                style={{ cursor: onSelectCategory && data.kind === 'bar' ? 'pointer' : 'default' }}
                onClick={() => {
                  if (onSelectCategory && data.kind === 'bar') onSelectCategory(p.label)
                }}
              >
                <title>{`${p.label || '∅'}: ${fmtNum(p.value)}`}</title>
              </rect>
            )
          })
        )}
        {data.series.map((p, i) => {
          if (data.series.length > 16 && i % Math.ceil(data.series.length / 12) !== 0) return null
          const cx = padL + stepX * (i + 0.5)
          return (
            <text
              key={i}
              x={cx}
              y={padT + innerH + 16}
              fontSize="10"
              fill="#475569"
              textAnchor="end"
              transform={`rotate(-32 ${cx} ${padT + innerH + 16})`}
              fontFamily="sans-serif"
            >
              {shortLabel(p.label || '∅', 14)}
            </text>
          )
        })}
      </svg>
    </div>
  )
}

export function PivotChartDialog({
  doc,
  hasView,
  onFilterCategory,
  close,
}: {
  doc: Doc
  hasView: boolean
  onFilterCategory: (column: number, value: string, filteredScope: boolean) => void
  close: () => void
}) {
  const [tab, setTab] = useState<Tab>('pivot')
  const [filtered, setFiltered] = useState(false)
  const [busy, setBusy] = useState(false)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [message, setMessage] = useState('')
  const [copied, setCopied] = useState(false)
  const [pivotPage, setPivotPage] = useState(0)
  const lastPivotReq = useRef<PivotRequest | null>(null)
  const lastChartReq = useRef<{ xColumn: number; filtered: boolean } | null>(null)
  const alive = useRef(true)

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])

  function cancelOrClose() {
    if (!busy) {
      close()
      return
    }
    if (canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      if (alive.current) {
        setError(String(e))
        setCanceling(false)
      }
    })
  }

  // Pivot state
  const [rowCol, setRowCol] = useState(0)
  const [colCol, setColCol] = useState<string>('')
  const [valCol, setValCol] = useState<string>(() => {
    const numIdx = doc.info.columns.findIndex((c) => c.kind === 'number')
    return numIdx >= 0 ? String(numIdx) : '0'
  })
  const [agg, setAgg] = useState<PivotAgg>('count')
  const [sortBy, setSortBy] = useState<PivotSort>('value_desc')
  const [topRows, setTopRows] = useState('50')
  const [topCols, setTopCols] = useState('15')
  const [pivot, setPivot] = useState<PivotResult | null>(null)

  // Chart state
  const [chartKind, setChartKind] = useState<ChartKind>('bar')
  const [xCol, setXCol] = useState(0)
  const [yCol, setYCol] = useState<string>(() => {
    const numIdx = doc.info.columns.findIndex((c) => c.kind === 'number')
    return numIdx >= 0 ? String(numIdx) : '0'
  })
  const [chartAgg, setChartAgg] = useState<PivotAgg>('count')
  const [maxItems, setMaxItems] = useState('12')
  const [chart, setChart] = useState<ChartData | null>(null)
  const grouped = chart?.series.find((point) => point.grouped)
  const svgRef = useRef<SVGSVGElement>(null)

  const needsValue = (a: PivotAgg) => a !== 'count'

  function buildPivotReq(): PivotRequest {
    return {
      rowColumn: rowCol,
      colColumn: colCol === '' ? null : Number(colCol),
      valueColumn: needsValue(agg) ? Number(valCol) : null,
      agg,
      filtered: hasView && filtered,
      topRows: Math.max(1, Math.min(500, Math.trunc(Number(topRows) || 50))),
      topCols: Math.max(1, Math.min(50, Math.trunc(Number(topCols) || 15))),
      sortBy,
    }
  }

  async function computePivot() {
    if (busy) return
    setError('')
    setMessage('')
    setPivot(null)
    setBusy(true)
    setCanceling(false)
    const req = buildPivotReq()
    try {
      const res = await request<PivotResult>('pivot', { id: doc.id, options: req })
      if (!alive.current) return
      lastPivotReq.current = req
      setPivotPage(0)
      setPivot(res)
    } catch (e) {
      if (alive.current) setError(String(e))
    } finally {
      if (alive.current) {
        setBusy(false)
        setCanceling(false)
      }
    }
  }

  async function exportPivotCsv() {
    if (busy || !pivot || !lastPivotReq.current) return
    setError('')
    setMessage('')
    setBusy(true)
    setCanceling(false)
    try {
      const res = await invoke<{ path: string; count: number } | null>('export_pivot', {
        id: doc.id,
        options: lastPivotReq.current,
        format: 'csv',
      })
      if (alive.current && res) {
        setMessage(`Tabla dinámica exportada a ${res.path} (${n(res.count)} filas).`)
      }
    } catch (e) {
      if (alive.current) setError(String(e))
    } finally {
      if (alive.current) {
        setBusy(false)
        setCanceling(false)
      }
    }
  }

  async function copyPivotTsv() {
    if (!pivot) return
    const head = [pivot.rowHeader, ...pivot.colKeys, 'Total']
    const lines = [tsvLine(head)]
    for (const r of pivot.rows) {
      lines.push(
        tsvLine([
          r.label,
          ...r.cells.map((c) => (c === null ? '' : String(c))),
          r.total === null ? '' : String(r.total),
        ]),
      )
    }
    lines.push(
      tsvLine([
        'Total',
        ...pivot.colTotals.map((c) => (c === null ? '' : String(c))),
        pivot.grandTotal === null ? '' : String(pivot.grandTotal),
      ]),
    )
    try {
      await navigator.clipboard.writeText(lines.join('\n'))
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1800)
    } catch (e) {
      setError(String(e))
    }
  }

  async function computeChart() {
    if (busy) return
    setError('')
    setMessage('')
    setChart(null)
    setBusy(true)
    setCanceling(false)
    const chartFiltered = hasView && filtered
    const clampedMax = Math.max(0, Math.min(2000, Math.trunc(Number(maxItems) || 0)))
    try {
      const needY =
        chartKind === 'scatter' ||
        (chartKind !== 'histogram' && chartAgg !== 'count')
      const res = await request<ChartData>('chart', {
        id: doc.id,
        options: {
          kind: chartKind,
          xColumn: xCol,
          yColumn: needY ? Number(yCol) : null,
          agg: chartAgg,
          filtered: chartFiltered,
          maxItems: clampedMax,
        },
      })
      if (!alive.current) return
      lastChartReq.current = { xColumn: xCol, filtered: chartFiltered }
      setChart(res)
    } catch (e) {
      if (alive.current) setError(String(e))
    } finally {
      if (alive.current) {
        setBusy(false)
        setCanceling(false)
      }
    }
  }

  async function saveSvg() {
    if (busy || !svgRef.current || !chart) return
    setError('')
    setMessage('')
    setCanceling(false)
    setBusy(true)
    try {
      const markup = new XMLSerializer().serializeToString(svgRef.current)
      const path = await invoke<string | null>('export_chart_svg', {
        svg: markup,
        name: `Grafico_${chart.kind}.svg`,
      })
      if (path) setMessage('Gráfico exportado a ' + path)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
      setCanceling(false)
    }
  }

  return (
    <Dialog
      wide
      title={'Tablas dinámicas y gráficos — «' + doc.info.name + '»'}
      icon={<BarChart3 />}
      close={cancelOrClose}
    >
      <div className="modalcontent formstack diffbody">
        <div className="audittabs" role="tablist" aria-label="Tablas dinámicas y gráficos">
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'pivot'}
            className={'btn' + (tab === 'pivot' ? ' on' : '')}
            disabled={busy}
            onClick={() => {
              setTab('pivot')
              setError('')
              setMessage('')
            }}
          >
            Tabla dinámica
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'chart'}
            className={'btn' + (tab === 'chart' ? ' on' : '')}
            disabled={busy}
            onClick={() => {
              setTab('chart')
              setError('')
              setMessage('')
            }}
          >
            Gráficos
          </button>
        </div>

        {hasView && (
          <label className="check">
            <input
              type="checkbox"
              checked={filtered}
              disabled={busy}
              onChange={(e) => {
                setFiltered(e.target.checked)
                setPivot(null)
                setChart(null)
              }}
            />
            Solo vista actual ({n(doc.info.status.count)} filas)
          </label>
        )}

        {tab === 'pivot' ? (
          <>
            <div className="readoptions joinoptions">
              <label>
                Filas
                <select
                  aria-label="Columna de filas"
                  disabled={busy}
                  value={rowCol}
                  onChange={(e) => setRowCol(Number(e.target.value))}
                >
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Columnas
                <select
                  aria-label="Columna de columnas"
                  disabled={busy}
                  value={colCol}
                  onChange={(e) => setColCol(e.target.value)}
                >
                  <option value="">Ninguna (1D)</option>
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Agregación
                <select
                  aria-label="Agregación"
                  disabled={busy}
                  value={agg}
                  onChange={(e) => setAgg(e.target.value as PivotAgg)}
                >
                  {(Object.keys(aggLabels) as PivotAgg[]).map((k) => (
                    <option key={k} value={k}>
                      {aggLabels[k]}
                    </option>
                  ))}
                </select>
              </label>
              {needsValue(agg) && (
                <label>
                  Valores
                  <select
                    aria-label="Columna de valores"
                    disabled={busy}
                    value={valCol}
                    onChange={(e) => setValCol(e.target.value)}
                  >
                    {doc.info.columns.map((c, i) => (
                      <option key={i} value={i}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <label>
                Ordenar filas
                <select
                  aria-label="Ordenar filas"
                  disabled={busy}
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as PivotSort)}
                >
                  <option value="value_desc">Total descendente</option>
                  <option value="value_asc">Total ascendente</option>
                  <option value="label_asc">Etiqueta A–Z</option>
                  <option value="label_desc">Etiqueta Z–A</option>
                </select>
              </label>
              <div className="readoptions joinoptions">
                <label>
                  Máx. filas
                  <input
                    aria-label="Máx. filas"
                    type="number"
                    min={1}
                    max={500}
                    value={topRows}
                    onChange={(e) => setTopRows(e.target.value)}
                  />
                </label>
                <label>
                  Máx. col.
                  <input
                    aria-label="Máx. columnas"
                    type="number"
                    min={1}
                    max={50}
                    value={topCols}
                    onChange={(e) => setTopCols(e.target.value)}
                  />
                </label>
              </div>
            </div>
            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn primary"
                disabled={busy}
                onClick={() => void computePivot()}
              >
                {busy ? 'Calculando…' : 'Calcular tabla'}
              </button>
              {pivot && (
                <>
                  <button type="button" className="btn" onClick={() => void copyPivotTsv()}>
                    {copied ? 'Copiado' : 'Copiar TSV'}
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={busy}
                    onClick={() => void exportPivotCsv()}
                  >
                    Exportar CSV
                  </button>
                </>
              )}
            </div>
          </>
        ) : (
          <>
            <div className="readoptions joinoptions">
              <label>
                Tipo de gráfico
                <select
                  aria-label="Tipo de gráfico"
                  disabled={busy}
                  value={chartKind}
                  onChange={(e) => {
                    setChartKind(e.target.value as ChartKind)
                    setChart(null)
                  }}
                >
                  <option value="bar">Barras</option>
                  <option value="line">Líneas</option>
                  <option value="pie">Sectores</option>
                  <option value="histogram">Histograma</option>
                  <option value="scatter">Dispersión (X vs Y)</option>
                </select>
              </label>
              <label>
                {chartKind === 'histogram' ? 'Columna numérica' : 'Eje X / Categoría'}
                <select
                  aria-label="Eje X"
                  disabled={busy}
                  value={xCol}
                  onChange={(e) => setXCol(Number(e.target.value))}
                >
                  {doc.info.columns.map((c, i) => (
                    <option key={i} value={i}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </label>
              {chartKind !== 'histogram' && chartKind !== 'scatter' && (
                <label>
                  Agregación
                  <select
                    aria-label="Agregación del gráfico"
                    disabled={busy}
                    value={chartAgg}
                    onChange={(e) => setChartAgg(e.target.value as PivotAgg)}
                  >
                    {(Object.keys(aggLabels) as PivotAgg[]).map((k) => (
                      <option key={k} value={k}>
                        {aggLabels[k]}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              {(chartKind === 'scatter' ||
                (chartKind !== 'histogram' && chartAgg !== 'count')) && (
                <label>
                  Eje Y / Valor
                  <select
                    aria-label="Eje Y"
                    disabled={busy}
                    value={yCol}
                    onChange={(e) => setYCol(e.target.value)}
                  >
                    {doc.info.columns.map((c, i) => (
                      <option key={i} value={i}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <label>
                {chartKind === 'histogram'
                  ? 'Intervalos'
                  : chartKind === 'scatter'
                    ? 'Máx. puntos'
                    : 'Máx. categorías'}
                <input
                  aria-label="Máx. elementos"
                  type="number"
                  min={2}
                  max={2000}
                  value={maxItems}
                  onChange={(e) => setMaxItems(e.target.value)}
                />
              </label>
            </div>
            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn primary"
                disabled={busy}
                onClick={() => void computeChart()}
              >
                {busy ? 'Generando…' : 'Generar gráfico'}
              </button>
              {chart && (
                <button type="button" className="btn" disabled={busy} onClick={() => void saveSvg()}>
                  Exportar SVG…
                </button>
              )}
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

        {tab === 'pivot' && pivot && (
          <>
            {(pivot.omittedRows > 0 ||
              pivot.omittedCols > 0 ||
              pivot.rowsCapped ||
              pivot.colsCapped) && (
              <div className="readwarning" role="status">
                <AlertTriangle />
                {pivot.omittedRows > 0 && `Grupos fuera del límite de vista previa: ${n(pivot.omittedRows)}. `}
                {pivot.omittedCols > 0 &&
                  `${n(pivot.omittedCols)} columnas agrupadas en «Otros». `}
                {pivot.rowsCapped && 'Se alcanzó el límite de 100.000 claves de fila. '}
                {pivot.colsCapped && 'Se alcanzó el límite de 2.000 claves de columna.'}
              </div>
            )}
            {pivot.rows.length > 100 && (
              <div className="replacechecks diffactions">
                <span className="hint">
                  Filas {n(pivotPage * 100 + 1)}–{n(Math.min(pivot.rows.length, pivotPage * 100 + 100))} de{' '}
                  {n(pivot.rows.length)}
                </span>
                <button
                  type="button"
                  className="btn"
                  disabled={pivotPage === 0}
                  onClick={() => setPivotPage((p) => Math.max(0, p - 1))}
                >
                  Anterior
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={(pivotPage + 1) * 100 >= pivot.rows.length}
                  onClick={() => setPivotPage((p) => p + 1)}
                >
                  Siguiente
                </button>
              </div>
            )}
            <div className="grouptablewrap">
              <table className="grouptable pivottable">
                <thead>
                  <tr>
                    <th>{pivot.rowHeader}</th>
                    {pivot.colKeys.map((ck, cki) => (
                      <th key={`${cki}-${ck}`} style={{ textAlign: 'right' }}>
                        {ck || '∅'}
                      </th>
                    ))}
                    <th style={{ textAlign: 'right' }}>Total</th>
                  </tr>
                </thead>
                <tbody>
                  {pivot.rows.slice(pivotPage * 100, pivotPage * 100 + 100).map((r, ri) => (
                    <tr key={`${pivotPage * 100 + ri}-${r.label}`}>
                      <td>
                        <button
                          type="button"
                          className="link rowjump"
                          disabled={busy}
                          onClick={() => {
                            const req = lastPivotReq.current
                            if (req) onFilterCategory(req.rowColumn, r.sourceLabel ?? r.label, req.filtered)
                          }}
                        >
                          {r.label || '∅'}
                        </button>
                      </td>
                      {r.cells.map((c, ci) => (
                        <td key={ci} style={{ textAlign: 'right' }} title={formatExactNumber(c)}>
                          {fmtNum(c)}
                        </td>
                      ))}
                      <td style={{ textAlign: 'right', fontWeight: 600 }} title={formatExactNumber(r.total)}>
                        {fmtNum(r.total)}
                      </td>
                    </tr>
                  ))}
                </tbody>
                <tfoot>
                  <tr>
                    <td>Total</td>
                    {pivot.colTotals.map((ct, ci) => (
                      <td key={ci} style={{ textAlign: 'right' }} title={formatExactNumber(ct)}>
                        {fmtNum(ct)}
                      </td>
                    ))}
                    <td style={{ textAlign: 'right' }} title={formatExactNumber(pivot.grandTotal)}>
                      {fmtNum(pivot.grandTotal)}
                    </td>
                  </tr>
                </tfoot>
              </table>
            </div>
          </>
        )}

        {tab === 'chart' && chart && (
          <>
            <div className="statsgrid">
              <div className="statcard">
                <span>Puntos / categorías</span>
                <b>{n(chart.series.length)}</b>
              </div>
              <div className="statcard">
                <span>Filas analizadas</span>
                <b>{n(chart.totalRows)}</b>
              </div>
              {chart.skippedRows > 0 && (
                <div className="statcard">
                  <span>Omitidas (no num.)</span>
                  <b>{n(chart.skippedRows)}</b>
                </div>
              )}
              {chart.correlation !== null && (
                <div className="statcard">
                  <span>Correlación r</span>
                  <b>{chart.correlation.toFixed(3)}</b>
                </div>
              )}
            </div>
            {(chart.omitted > 0 || chart.sampled || chart.capped) && (
              <div className="hint">
                {chart.omitted > 0 &&
                  (grouped
                    ? `${n(chart.omitted)} categorías adicionales agrupadas en «${grouped.label}». `
                    : `${n(chart.omitted)} categorías adicionales omitidas. `)}
                {chart.sampled && 'Muestreo determinístico aplicado para el dibujo (r usa el 100% de pares). '}
                {chart.capped && 'Se alcanzó el límite de 100.000 grupos.'}
              </div>
            )}
            <ChartSvg
              data={chart}
              svgRef={svgRef}
              onSelectCategory={
                !busy && (chart.kind === 'bar' || chart.kind === 'pie')
                  ? (label) => {
                      const req = lastChartReq.current
                      if (req) onFilterCategory(req.xColumn, label, req.filtered)
                    }
                  : undefined
              }
            />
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
