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
  if (value === 0 || Object.is(value, -0)) return 0
  // Remove binary float dust (e.g. 0.30000000000000004 -> 0.3) while keeping 15 sig figs.
  const cleaned = Number(value.toPrecision(15))
  return cleaned === 0 || Object.is(cleaned, -0) ? 0 : cleaned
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
  const clean = value === 0 || Object.is(value, -0) ? 0 : value
  return String(clean)
}
