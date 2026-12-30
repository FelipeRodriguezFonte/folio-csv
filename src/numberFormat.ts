// Shared Spanish numeric formatter for analysis views.
// Reuses Intl.NumberFormat instances to avoid per-cell allocation overhead.
const standardFmt = new Intl.NumberFormat('es-ES', {
  useGrouping: true,
  maximumFractionDigits: 6,
})

const smallFmt = new Intl.NumberFormat('es-ES', {
  useGrouping: true,
  maximumSignificantDigits: 6,
})

const scientificFmt = new Intl.NumberFormat('es-ES', {
  notation: 'scientific',
  maximumSignificantDigits: 6,
})

export function normalizeNumber(value: number): number {
  return value === 0 || Object.is(value, -0) ? 0 : value
}

export function formatDecimal(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—'
  const clean = normalizeNumber(value)
  if (clean === 0) return '0'
  const abs = Math.abs(clean)
  if (abs < 1e-9 || abs >= 1e15) return scientificFmt.format(clean)
  if (abs < 1e-3) return smallFmt.format(clean)
  return standardFmt.format(clean)
}

export function formatExactNumber(value: number | null | undefined): string | undefined {
  if (value === null || value === undefined || !Number.isFinite(value)) return undefined
  return String(normalizeNumber(value))
}
