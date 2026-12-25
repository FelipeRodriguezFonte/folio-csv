import { useEffect, useState } from 'react'
import { Timer } from 'lucide-react'
import { n, type QueryTiming } from './model'

const seconds = new Intl.NumberFormat('es-ES', { minimumFractionDigits: 2, maximumFractionDigits: 2 })
const liveSeconds = new Intl.NumberFormat('es-ES', { minimumFractionDigits: 1, maximumFractionDigits: 1 })

function duration(ms: number) {
  if (ms < 1) return '<1 ms'
  if (ms < 999.5) return Math.round(ms) + ' ms'
  return seconds.format(ms / 1000) + ' s'
}

// Keep clock ticks local so they never repaint the virtualized grid.
export function QueryTime({ startedAt, timing }: { startedAt?: number; timing?: QueryTiming }) {
  const [, tick] = useState(0)
  useEffect(() => {
    if (startedAt === undefined) return
    const timer = window.setInterval(() => tick((t) => t + 1), 100)
    return () => window.clearInterval(timer)
  }, [startedAt])

  if (startedAt === undefined && !timing) return null
  const elapsed =
    startedAt !== undefined
      ? liveSeconds.format((performance.now() - startedAt) / 1000) + ' s'
      : duration(timing!.elapsedMs)
  const label = startedAt !== undefined ? 'En curso' : timing!.label
  const execution = startedAt === undefined ? timing?.execution : null
  const method =
    execution &&
    {
      cache: 'Caché',
      incremental: 'Incremental',
      parallel: 'Paralelo',
      sequential: 'Secuencial',
    }[execution.mode]
  const description = execution
    ? execution.mode === 'cache'
      ? 'Resultado recuperado de la caché del archivo.'
      : method +
        ' · ' +
        n(execution.candidates) +
        ' filas evaluadas · ' +
        execution.workers +
        (execution.workers === 1 ? ' hilo.' : ' hilos.')
    : ''
  return (
    <>
      <em />
      <span
        className="query-time"
        role={startedAt !== undefined ? 'timer' : 'status'}
        aria-label={label + ' ' + elapsed}
        data-mode={execution?.mode}
        aria-description={description}
        title={[
          label + ' · ' + elapsed,
          description,
          'Tiempo desde el envío de la consulta hasta recibir el resultado.',
        ]
          .filter(Boolean)
          .join('\n')}
      >
        <Timer aria-hidden="true" />
        <span>{label}</span>
        <b>{elapsed}</b>
        {method && <span className="query-method">{method}</span>}
      </span>
    </>
  )
}
