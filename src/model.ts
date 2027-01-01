import { invoke } from '@tauri-apps/api/core'
export type Format = {
  separator: string | null
  collapseSpaces?: boolean
  encoding: string | null
  noHeader: boolean
  kind?: 'csv' | 'json' | 'json_root' | 'jsonl' | 'xlsx' | 'parquet' | null
  flatten?: boolean
  jsonDepth?: number | null
  sheet?: string | null
  compressed?: boolean
}
export function isJsonFormat(f: Format) {
  return f.kind === 'json' || f.kind === 'json_root' || f.kind === 'jsonl'
}
export type Column = { name: string; kind: 'text' | 'date' | 'number' | 'status'; width: number }
export type Execution = {
  mode: 'parallel' | 'sequential' | 'incremental' | 'cache'
  workers: number
  candidates: number
}
export type Status = {
  total: number
  count: number
  ready: boolean
  progress: number
  error: string | null
  width: number
  revision: number
  undo: boolean
  redo: boolean
  changes: number
  duplicatesOnly: boolean
  work: number
  execution: Execution | null
}
export type Info = {
  name: string
  path: string | null
  size: number
  format: Format
  columns: Column[]
  columnKeys: number[]
  defaults: string[]
  query: Query
  sort: Sort | null
  sorts?: Sort[]
  status: Status
}
export type Rule = { column: number; op: string; value: string; value2: string }
export type Mode = 'all' | 'any'
export type Group = { mode: Mode; rules: Rule[] }
export type Query = { search: string; caseSensitive: boolean; groups: Group[]; mode: Mode }
export type Sort = { column: number; desc: boolean }
export function getSorts(item: { sort?: Sort | null; sorts?: Sort[] }): Sort[] {
  if (item.sorts && item.sorts.length > 0) return item.sorts
  return item.sort ? [item.sort] : []
}
export type ReplaceRequest = {
  find: string
  replace: string
  column: number | null
  caseSensitive: boolean
  regex: boolean
  filteredOnly: boolean
  dryRun: boolean
}
export type ReplaceResult = {
  matches: number
  cells: number
  rows: number
  capped: boolean
  status: Status | null
}
export type SelectionSummary = {
  cells: number
  nonEmpty: number
  numericCount: number
  sum: number
  avg: number
  partial: boolean
}
export function integerInRange(raw: string, min: number, max = Number.MAX_SAFE_INTEGER) {
  const value = Number(raw)
  return Number.isFinite(value) ? Math.min(max, Math.max(min, Math.trunc(value))) : min
}

export function parseCellNumber(raw: string): number | null {
  const s = raw.trim()
  if (!/^[+-]?(?:\d+(?:[.,]\d*)?|[.,]\d+)(?:[eE][+-]?\d+)?$/.test(s)) return null
  const num = Number(s.replace(',', '.'))
  return Number.isFinite(num) ? num : null
}
export type SaveOptions = {
  filtered: boolean
  bom: boolean
  onlyVisible: boolean
  format: 'csv' | 'tsv' | 'json' | 'jsonl' | 'xlsx'
}
export type ColumnStats = {
  column: number
  total: number
  filtered: boolean
  nonEmpty: number
  empty: number
  unique: number
  uniqueCapped: boolean
  numericCount: number
  sum: number | null
  avg: number | null
  min: number | null
  max: number | null
  top: [string, number][]
}
export type GroupRow = {
  value: string
  count: number
  numericCount: number
  sum: number | null
  avg: number | null
  min: number | null
  max: number | null
}
export type GroupResult = {
  column: number
  valueColumn: number | null
  total: number
  filtered: boolean
  groups: GroupRow[]
  capped: boolean
}
export type DuplicateResult = {
  totalRows: number
  duplicateRows: number
  redundantRows: number
  duplicateGroups: number
  capped: boolean
  status: Status | null
}
export type TransformOp =
  'trim' | 'collapse_spaces' | 'upper' | 'lower' | 'title' | 'comma_to_dot' | 'dot_to_comma'
export type DiffCell = { columnA: number; columnB: number; column: string; before: string; after: string }
export type DiffRow = {
  rowA: number | null
  rowB: number | null
  kind: 'added' | 'removed' | 'modified'
  key: string
  changes: DiffCell[]
}
export type DiffResult = {
  columnPairs: [number, number][]
  commonColumns: string[]
  onlyInA: string[]
  onlyInB: string[]
  ignoredColumns?: string[]
  rowsA: number
  rowsB: number
  added: number
  removed: number
  modified: number
  unchanged: number
  samples: DiffRow[]
  samplesCapped: boolean
  keyCapped: boolean
  repeatedKey: boolean
  suggestedKey: number | null
}
export type RecentFile = { path: string; name: string }
export type JoinKind = 'inner' | 'left' | 'right' | 'full' | 'anti_left'
export type JoinRequest = {
  kind: JoinKind
  leftKeys: number[]
  rightKeys: number[]
  caseSensitive: boolean
  trimKeys: boolean
  rightColumns: number[] | null
  suffixB: string
  format: 'csv' | 'tsv'
  bom: boolean
}
export type JoinPreview = {
  columns: string[]
  rows: string[][]
  matchedRows: number
  unmatchedA: number
  unmatchedB: number
  outputRows: number
  manyToManyKeys: number
  countsEstimated: boolean
}
export type JoinResult = {
  columns: string[]
  matchedRows: number
  unmatchedA: number
  unmatchedB: number
  outputRows: number
  manyToManyKeys: number
}
export type ConcatMode = 'union' | 'intersection' | 'positional'
export type ConcatRequest = {
  mode: ConcatMode
  caseSensitive: boolean
  sourceColumn: string | null
  deduplicate: boolean
  filteredOnly: boolean
  format: 'csv' | 'tsv'
  bom: boolean
}
export type ConcatPreview = {
  columns: string[]
  omittedColumns: string[]
  totalInputRows: number
  outputRows: number
  duplicatesRemoved: number
  rows: string[][]
}
export type ConcatResult = {
  columns: string[]
  omittedColumns: string[]
  outputRows: number
  duplicatesRemoved: number
}
export type SplitMode = 'by_rows' | 'by_parts' | 'by_column'
export type SplitRequest = {
  mode: SplitMode
  rowsPerFile: number | null
  parts: number | null
  column: number | null
  filtered: boolean
  includeHeader: boolean
  prefix: string
  format: 'csv' | 'tsv'
  bom: boolean
  overwrite: boolean
}
export type SplitFileInfo = { name: string; rows: number }
export type SplitPreview = {
  filesCreated: number
  totalRows: number
  files: SplitFileInfo[]
  listTruncated: boolean
}
export type SplitResult = SplitPreview
export type AuditRequest = { filtered: boolean }
export type AnomalySample = { row: number; logicalRow: number; kind: string; value: string }
export type ColumnAudit = {
  column: number
  name: string
  inferredType: string
  nonEmpty: number
  empty: number
  emptyPct: number
  unique: number
  uniqueCapped: boolean
  isUniqueKey: boolean
  minLen: number
  maxLen: number
  whitespaceIssues: number
  controlCharIssues: number
  mixedTypeIssues: number
  inconsistentCaseGroups: number
  outlierCount: number
  sampleIssueRows: AnomalySample[]
}
export type StructureReport = {
  expectedFields: number
  records: number
  shortRows: number
  longRows: number
  malformedQuotes: number
  affectedRecords: number
  samples: { line: number; fields: number; quote: 'unclosed' | 'unexpected' | 'afterClosing' | null; header: boolean }[]
}
export type AuditReport = {
  structure: StructureReport | null
  totalRows: number
  totalColumns: number
  filtered: boolean
  healthScore: number
  emptyRows: number
  totalIssues: number
  columns: ColumnAudit[]
}
export type ValidationRuleKind =
  | 'not_empty'
  | 'unique'
  | 'type'
  | 'range'
  | 'length'
  | 'regex'
  | 'allowed_values'
export type ValidationRule = {
  column: number
  kind: ValidationRuleKind
  param: string
  param2: string
  caseSensitive: boolean
}
export type ValidationRequest = { filtered: boolean; rules: ValidationRule[] }
export type RuleSummary = {
  ruleIndex: number
  column: number
  columnName: string
  kind: string
  label: string
  violations: number
  uniqueCapped: boolean
}
export type ViolationSample = {
  row: number
  logicalRow: number
  column: number
  columnName: string
  ruleLabel: string
  value: string
}
export type ValidationReport = {
  totalRows: number
  validRows: number
  invalidRows: number
  totalViolations: number
  filtered: boolean
  perRule: RuleSummary[]
  samples: ViolationSample[]
  samplesCapped: boolean
}
export type FormulaRequest = {
  expression: string
  targetColumn: number | null
  newColumnName: string | null
  insertAt: number | null
  filteredOnly: boolean
  dryRun: boolean
}
export type FormulaPreviewRow = { row: number; value: string; error: string | null }
export type FormulaErrorSample = { row: number; message: string }
export type FormulaResult = {
  columnsCreated: string[]
  affectedRows: number
  cellsChanged: number
  errorCount: number
  sampleErrors: FormulaErrorSample[]
  preview: FormulaPreviewRow[]
  capped: boolean
  info: Info | null
}
export type AdvancedTransform =
  | {
      kind: 'split_column'
      column: number
      delimiter: string
      regex: boolean
      maxParts: number
      prefix: string
      trimParts: boolean
      keepOriginal: boolean
    }
  | {
      kind: 'merge_columns'
      columns: number[]
      separator: string
      newName: string
      skipEmpty: boolean
      removeOriginals: boolean
    }
  | {
      kind: 'fill_blanks'
      column: number
      mode: 'down' | 'up' | 'constant'
      value: string
      filteredOnly: boolean
    }
  | {
      kind: 'regex_extract'
      column: number
      pattern: string
      group: number
      newName: string
      fallback: string
    }
export type AdvancedTransformRequest = { dryRun: boolean; op: AdvancedTransform }
export type AdvancedTransformResult = {
  columnsCreated: string[]
  affectedRows: number
  cellsChanged: number
  overflowRows: number
  previewColumns: string[]
  previewRows: string[][]
  capped: boolean
  info: Info | null
}
export type RecipeStep =
  | { kind: 'transform_column'; column: string; op: TransformOp }
  | {
      kind: 'replace'
      column: string | null
      find: string
      replace: string
      caseSensitive: boolean
      regex: boolean
    }
  | { kind: 'deduplicate'; columns: string[]; caseSensitive?: boolean }
  | {
      kind: 'formula'
      expression: string
      targetColumn: string | null
      newColumnName: string | null
    }
  | {
      kind: 'split_column'
      column: string
      delimiter: string
      regex: boolean
      maxParts: number
      prefix: string
      trimParts: boolean
      keepOriginal: boolean
    }
  | {
      kind: 'merge_columns'
      columns: string[]
      separator: string
      newName: string
      skipEmpty: boolean
      removeOriginals: boolean
    }
  | { kind: 'fill_blanks'; column: string; mode: 'down' | 'up' | 'constant'; value: string }
  | {
      kind: 'regex_extract'
      column: string
      pattern: string
      group: number
      newName: string
      fallback: string
    }
  | {
      kind: 'filter_keep'
      column: string
      op: string
      value: string
      value2: string
      caseSensitive: boolean
    }
  | { kind: 'add_column'; name: string; initial: string }
  | { kind: 'remove_column'; column: string }
export type Recipe = {
  version: number
  name: string
  description: string
  steps: RecipeStep[]
}
export type StepReport = {
  index: number
  kind: string
  summary: string
  rowsAfter: number
  columnsAfter: number
}
export type RecipeRunResult = {
  steps: StepReport[]
  finalColumns: string[]
  finalRows: number
  info: Info | null
}
export type BatchOptions = {
  format: 'csv' | 'tsv' | 'json' | 'jsonl' | 'xlsx'
  bom: boolean
  suffix: string
  overwrite: boolean
}
export type BatchFileReport = {
  inputName: string
  outputName: string | null
  ok: boolean
  rowsIn: number
  rowsOut: number
  stepsApplied: number
  error: string | null
}
export type BatchRunResult = {
  totalFiles: number
  succeeded: number
  failed: number
  files: BatchFileReport[]
}
export type PivotAgg = 'count' | 'count_non_empty' | 'sum' | 'avg' | 'min' | 'max'
export type PivotSort = 'value_desc' | 'value_asc' | 'label_asc' | 'label_desc'
export type PivotRequest = {
  rowColumn: number
  colColumn: number | null
  valueColumn: number | null
  agg: PivotAgg
  filtered: boolean
  topRows: number
  topCols: number
  sortBy: PivotSort
}
export type PivotRow = { label: string; sourceLabel?: string; cells: (number | null)[]; total: number | null }
export type PivotResult = {
  rowHeader: string
  colHeader: string | null
  valueHeader: string | null
  agg: PivotAgg
  colKeys: string[]
  rows: PivotRow[]
  colTotals: (number | null)[]
  grandTotal: number | null
  totalInputRows: number
  totalRowGroups: number
  totalColGroups: number
  omittedRows: number
  omittedCols: number
  rowsCapped: boolean
  colsCapped: boolean
}
export type ChartKind = 'bar' | 'line' | 'pie' | 'histogram' | 'scatter'
export type ChartRequest = {
  kind: ChartKind
  xColumn: number
  yColumn: number | null
  agg: PivotAgg
  filtered: boolean
  maxItems: number
}
export type ChartPoint = {
  grouped: boolean
  label: string
  value: number
  count: number
  x: number | null
  y: number | null
}
export type ChartData = {
  kind: ChartKind
  xLabel: string
  yLabel: string
  totalRows: number
  series: ChartPoint[]
  totalGroups: number
  omitted: number
  skippedRows: number
  capped: boolean
  sampled: boolean
  correlation: number | null
}
export type SqlTableInfo = {
  rowLimit: number
  id: number
  name: string
  alias: string
  columns: string[]
  rows: number
}
export type SqlResult = {
  columns: string[]
  rows: string[][]
  totalRows: number
  truncated: boolean
  elapsedMs: number
}

function parseExportNumber(raw: string): number | null {
  if (!/^-?(?:0|[1-9]\d*)(?:\.\d+)?$/.test(raw) || raw === '-0') return null
  const n = Number(raw)
  if (!Number.isFinite(n) || (Number.isInteger(n) && !Number.isSafeInteger(n))) return null
  const canonical = raw.replace(/(\.\d*?)0+$/, '$1').replace(/\.$/, '')
  // JS switches to exponent notation below 1e-6. Compare the same digits as Rust.
  const rendered = String(n).replace(/^(-?)(\d)\.?(\d*)e-(\d+)$/, (_, sign, first, rest, places) =>
    sign + '0.' + '0'.repeat(Number(places) - 1) + first + rest,
  )
  if (rendered !== canonical && !(canonical === '-0' && n === 0)) return null
  return n
}

function toTypedJsonValue(raw: string): unknown {
  if (raw === '') return null
  const num = parseExportNumber(raw)
  if (num !== null) return num
  return raw
}

export function formatRowsAsJson(headers: string[], rows: string[][]): string {
  const reserved = new Set(headers)
  const next = new Map<string, number>()
  const keys = headers.map((header) => {
    let n = next.get(header) ?? 1
    let key = header
    if (n > 1) {
      do {
        key = header + ' (' + n++ + ')'
      } while (reserved.has(key))
      reserved.add(key)
    }
    next.set(header, Math.max(2, n))
    return key
  })
  const items = rows.map((row) => {
    const obj: Record<string, unknown> = Object.create(null)
    keys.forEach((h, i) => {
      obj[h] = toTypedJsonValue(row[i] ?? '')
    })
    return obj
  })
  return JSON.stringify(items, null, 2)
}

export const tsvLine = (fields: string[]) =>
  fields.map((s) => (/[\t\r\n"]/.test(s) ? '"' + s.replaceAll('"', '""') + '"' : s)).join('\t')

// Parse one logical TSV row. Leave multi-row or malformed text intact for a single cell.
export function parseTsvRow(raw: string): string[] | null {
  if (!raw.includes('\t')) return null
  const line = raw.replace(/\r?\n$/, '')
  const fields: string[] = []
  let i = 0
  while (true) {
    let value = ''
    if (line[i] === '"') {
      i++
      while (true) {
        const end = line.indexOf('"', i)
        if (end < 0) return null
        value += line.slice(i, end)
        i = end + 1
        if (line[i] !== '"') break
        value += '"'
        i++
      }
    } else {
      const start = i
      while (i < line.length && line[i] !== '\t') {
        if (line[i] === '\r' || line[i] === '\n') return null
        i++
      }
      value = line.slice(start, i)
    }
    fields.push(value)
    if (i === line.length) return fields
    if (line[i++] !== '\t') return null
  }
}

export const clipboardCell = (value: string) => (value.includes('\t') ? tsvLine([value]) : value)

function escapeMarkdownCell(raw: string): string {
  // Single-pass escape for pipes and line breaks so no double-escaping can happen.
  return raw.replace(/\r\n|[\r\n|\\]/g, (m) => (m === '|' || m === '\\' ? '\\' + m : '<br>'))
}

export function formatRowsAsMarkdown(headers: string[], rows: string[][]): string {
  const head = '| ' + headers.map(escapeMarkdownCell).join(' | ') + ' |'
  const sep = '| ' + headers.map(() => '---').join(' | ') + ' |'
  const body = rows.map(
    (row) => '| ' + headers.map((_, i) => escapeMarkdownCell(row[i] ?? '')).join(' | ') + ' |',
  )
  return [head, sep, ...body].join('\n')
}

function escapeSqlIdent(raw: string): string {
  return '"' + raw.replaceAll('"', '""') + '"'
}

function toSqlLiteral(raw: string): string {
  if (raw === '') return 'NULL'
  // SQL INSERT accepts unambiguous local decimals as numeric literals.
  const decimal = /^-?\d+,\d+$/.test(raw) && !/^-?[1-9]\d*,\d{3}$/.test(raw) ? raw.replace(',', '.') : raw
  const num = parseExportNumber(decimal)
  if (num !== null) return String(num)
  // Single-pass quote doubling for SQL string literals.
  return "'" + raw.replaceAll("'", "''") + "'"
}

export function formatRowsAsSql(tableName: string, headers: string[], rows: string[][]): string {
  if (new Set(headers).size !== headers.length)
    throw new Error('Hay columnas repetidas. Selecciona columnas con nombres distintos para copiar SQL.')
  const base = tableName.replace(/\.gz$/i, '').replace(/\.[^.]*$/, '') || 'tabla'
  const tbl = escapeSqlIdent(base)
  const cols = headers.map(escapeSqlIdent).join(', ')
  return rows
    .map((row) => {
      const vals = headers.map((_, i) => toSqlLiteral(row[i] ?? '')).join(', ')
      return `INSERT INTO ${tbl} (${cols}) VALUES (${vals});`
    })
    .join('\n')
}
export function splitList(input: string): string[] {
  const items: string[] = []
  let current = ''
  let escaped = false
  for (const c of input) {
    if (escaped) {
      current += c === '|' || c === '\\' ? c : '\\' + c
      escaped = false
    } else if (c === '\\') {
      escaped = true
    } else if (c === '|') {
      items.push(current.trim())
      current = ''
    } else {
      current += c
    }
  }
  if (escaped) current += '\\'
  items.push(current.trim())
  return items.filter(Boolean)
}
export function joinList(values: string[]): string {
  return values.map((v) => v.replaceAll('\\', '\\\\').replaceAll('|', '\\|')).join('|')
}
export type View = { name: string; query: Query; sort: Sort | null; sorts?: Sort[] }
export type QueryTiming = {
  label: 'Filtro' | 'Filtro y orden' | 'Orden'
  elapsedMs: number
  execution: Execution | null
}
export type Doc = {
  recoveryToken?: string
  id: number
  info: Info
  query: Query
  sort: Sort | null
  sorts: Sort[]
  order: number[]
  frozen: number
  views: View[]
  hidden: number[]
  widths: Record<number, number>
  saved: number
  timing?: QueryTiming
}
export type Row = { id: number; added: boolean; cells: string[]; changed: number[]; truncated: number[] }
export type ThemeId =
  | 'system'
  | 'light'
  | 'paper'
  | 'nord-light'
  | 'contrast-light'
  | 'dawn'
  | 'latte'
  | 'aubergine'
  | 'dark'
  | 'nord'
  | 'espresso'
  | 'midnight'
  | 'dracula'
  | 'arctic'
  | 'tokyo'
  | 'gruvbox'
  | 'synthwave'
export type ThemeMeta = {
  id: ThemeId
  name: string
  group: 'auto' | 'light' | 'dark'
  swatches: [string, string, string, string]
}
export const themes: ThemeMeta[] = [
  {
    id: 'system',
    name: 'Como el sistema',
    group: 'auto',
    swatches: ['#ffffff', '#181e24', '#087f69', '#647080'],
  },
  { id: 'light', name: 'Claro', group: 'light', swatches: ['#ffffff', '#f5f7f8', '#087f69', '#19232e'] },
  { id: 'paper', name: 'Papel', group: 'light', swatches: ['#fbf8f1', '#f2ece0', '#a9511f', '#2b241d'] },
  {
    id: 'nord-light',
    name: 'Glaciar',
    group: 'light',
    swatches: ['#f8fafc', '#edf2f7', '#2d5fa8', '#1e293b'],
  },
  {
    id: 'contrast-light',
    name: 'Alto contraste',
    group: 'light',
    swatches: ['#ffffff', '#efefef', '#005a46', '#0a0f14'],
  },
  {
    id: 'dawn',
    name: 'Amanecer',
    group: 'light',
    swatches: ['#faf4ed', 'linear-gradient(#f8d3c5, #dccbea)', '#975366', '#464261'],
  },
  {
    id: 'latte',
    name: 'Latte',
    group: 'light',
    swatches: ['#eff1f5', 'linear-gradient(#7428d8, #1b57d6)', '#8538ea', '#33364d'],
  },
  {
    id: 'aubergine',
    name: 'Berenjena',
    group: 'light',
    swatches: ['#f8f4f9', 'linear-gradient(#5a1a61, #2f0a33)', '#611f69', '#1d1c1d'],
  },
  { id: 'dark', name: 'Oscuro', group: 'dark', swatches: ['#181e24', '#13191e', '#63d7b8', '#f3f6f7'] },
  {
    id: 'nord',
    name: 'Noche nórdica',
    group: 'dark',
    swatches: ['#222732', '#1b202a', '#7eb6e6', '#e2e8f0'],
  },
  {
    id: 'espresso',
    name: 'Grafito cálido',
    group: 'dark',
    swatches: ['#1d1a18', '#161412', '#e39a54', '#ebe5dd'],
  },
  {
    id: 'midnight',
    name: 'Medianoche',
    group: 'dark',
    swatches: ['#0e1116', '#090b0f', '#8b9cf7', '#e6ebf5'],
  },
  {
    id: 'dracula',
    name: 'Dracula',
    group: 'dark',
    swatches: ['#282a36', 'linear-gradient(#5b3f8c, #2b2440)', '#ff7cc7', '#f8f8f2'],
  },
  {
    id: 'arctic',
    name: 'Nord',
    group: 'dark',
    swatches: ['#2e3440', 'linear-gradient(#3f6a8c, #2b3a50)', '#88c0d0', '#fafbfc'],
  },
  {
    id: 'tokyo',
    name: 'Tokyo Night',
    group: 'dark',
    swatches: ['#1a1b26', 'linear-gradient(#2c3f86, #3d2160)', '#7aa2f7', '#c0caf5'],
  },
  {
    id: 'gruvbox',
    name: 'Gruvbox',
    group: 'dark',
    swatches: ['#282828', 'linear-gradient(#8a3a08, #3a2015)', '#fabd2f', '#fbf1c7'],
  },
  {
    id: 'synthwave',
    name: 'Neón',
    group: 'dark',
    swatches: ['#262335', 'linear-gradient(#8a1f82, #1f2a78)', '#ff7edb', '#ffffff'],
  },
]
export const isValidTheme = (v: unknown): v is ThemeId =>
  typeof v === 'string' && themes.some((t) => t.id === v)
export type Prefs = {
  density: 'compact' | 'normal' | 'wide'
  theme: ThemeId
  sample: boolean
  recovery?: boolean
}
export const clean = (): Query => ({ search: '', caseSensitive: false, mode: 'all', groups: [] })
export const newRule = (column = 0, op = 'contains', value = ''): Rule => ({ column, op, value, value2: '' })
export const single = (rule: Rule): Query => ({ ...clean(), groups: [{ mode: 'all', rules: [rule] }] })
export const hasFilters = (q: Query) => !!(q.search || q.groups.length)
// A clicked value narrows every existing alternative and keeps its exact case.
export function restrictToValue(query: Query, column: number, value: string): Query {
  const match = newRule(column, value === '' ? 'empty' : 'exact', value)
  if (query.mode === 'all' || query.groups.length < 2)
    return { ...query, mode: 'all', groups: [...query.groups, { mode: 'all', rules: [match] }] }
  return {
    ...query,
    groups: query.groups.flatMap((group): Group[] =>
      group.mode === 'all'
        ? [{ mode: 'all', rules: [...group.rules, { ...match }] }]
        : group.rules.map((rule) => ({ mode: 'all', rules: [rule, { ...match }] })),
    ),
  }
}
export const demoViews: View[] = [
  { name: 'Pendientes', query: single(newRule(7, 'eq', 'Pendiente')), sort: null },
  { name: 'En tránsito', query: single(newRule(7, 'eq', 'En tránsito')), sort: null },
  { name: 'Más de 500 €', query: single(newRule(6, 'gt', '500')), sort: { column: 6, desc: true } },
]
export const formats: Record<string, string> = {
  ',': 'Coma',
  ';': 'Punto y coma',
  '\t': 'Tabulador',
  '|': 'Barra vertical',
  ':': 'Dos puntos',
  '#': 'Almohadilla',
  '~': 'Virgulilla',
  ' ': 'Espacio simple',
  '||': 'Doble barra vertical',
  '::': 'Doble dos puntos',
}
export function separatorLabel(f: Format) {
  const gz = f.compressed ? ' · GZ' : ''
  if (f.kind === 'xlsx') return 'Excel' + (f.sheet ? ' · ' + f.sheet : '')
  if (f.kind === 'parquet') return 'Parquet'
  if (isJsonFormat(f)) {
    const name = f.kind === 'json_root' ? 'JSON · Objeto completo' : f.kind === 'jsonl' ? 'JSON Lines' : 'JSON'
    const depth = f.jsonDepth ?? (f.flatten === false ? 1 : 3)
    return name + ' · ' + depth + (depth === 1 ? ' nivel' : ' niveles') + gz
  }
  if (f.collapseSpaces) return 'Uno o más espacios' + gz
  const sep = f.separator
  if (sep === null) return 'Automático' + gz
  const name = Object.hasOwn(formats, sep) ? formats[sep] : 'Personalizado'
  return (sep === '\t' || sep === ' ' ? name : name + ' (' + sep.replaceAll(' ', '␣') + ')') + gz
}
export const ops: Record<string, string> = {
  contains: 'contiene',
  notContains: 'no contiene',
  eq: 'es igual a',
  exact: 'es idéntico a (Aa)',
  neq: 'es distinto de',
  starts: 'empieza por',
  ends: 'termina en',
  empty: 'está vacío',
  notEmpty: 'no está vacío',
  gt: 'es mayor que',
  gte: 'es mayor o igual',
  lt: 'es menor que',
  lte: 'es menor o igual',
  between: 'está entre',
  in: 'es uno de',
  notIn: 'no es uno de',
  regex: 'coincide con regex',
}
export const request = <T>(action: string, params: object = {}) =>
  invoke<T>('dispatch', { request: { action, ...params } }).then((result) => {
    const warning = (result as { recoveryWarning?: string } | null)?.recoveryWarning
    if (warning) window.dispatchEvent(new CustomEvent('folio-recovery-warning', { detail: warning }))
    return result
  })
export const formatNum = new Intl.NumberFormat('es-ES', { useGrouping: true })
export const n = (v: number) => formatNum.format(v)
export const sizeText = (bytes: number) => {
  let i = 0
  while (bytes >= 1000 && i < 4) {
    i++
    bytes /= 1000
  }
  return bytes.toLocaleString('es-ES', { maximumFractionDigits: 1 }) + ' ' + ['B', 'KB', 'MB', 'GB', 'TB'][i]
}
export const mac = /Mac/.test(navigator.platform)
export const mod = mac ? '⌘' : 'Ctrl'
export const persisted = <T>(key: string, fallback: T): T => {
  try {
    return JSON.parse(localStorage.getItem('folio:' + key) ?? 'null') ?? fallback
  } catch {
    return fallback
  }
}
export const persist = (key: string, value: unknown) => {
  try {
    localStorage.setItem('folio:' + key, JSON.stringify(value))
  } catch {
    // Ignore storage quota or private-mode restrictions cleanly.
  }
}
export const keyFor = (info: Info) =>
  'views:' + (info.path ?? 'demo') + ':' + JSON.stringify(info.columns.map((c) => c.name))
export const defaultFormat: Format = { separator: null, encoding: null, noHeader: false }
