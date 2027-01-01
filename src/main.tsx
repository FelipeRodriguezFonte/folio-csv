import { readSession, sessionTabs, type SessionTab } from './recovery'
import { CompareDialog } from './CompareDialog'
import { ConcatDialog, JoinDialog, SplitDialog } from './CombineDialogs'
import { AuditDialog } from './AuditDialog'
import { FormulaDialog } from './FormulaDialog'
import { RecipeDialog } from './RecipeDialog'
import { PivotChartDialog } from './PivotChartDialog'
import { SqlDialog } from './SqlDialog'
import { formatDecimal, formatExactNumber } from './numberFormat'
import React, { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { listen } from '@tauri-apps/api/event'
import {
  PanelLeft,
  FolderOpen,
  FileSearch,
  Plus,
  ChevronDown,
  FileSpreadsheet,
  FileUp,
  Bookmark,
  Settings2,
  Keyboard,
  Search,
  Undo2,
  Redo2,
  ListFilter,
  ArrowDownUp,
  Columns3,
  Rows3,
  X,
  Table2,
  HardDrive,
  Check,
  ArrowUpFromLine,
  CornerDownRight,
  LocateFixed,
  AlertTriangle,
  LoaderCircle,
  Trash2,
  ArrowRight,
  Ellipsis,
  BookmarkPlus,
  CaseSensitive,
  FileDown,
  SlidersHorizontal,
  CheckCircle2,
  ReplaceAll,
  Layers,
  Copy,
  Wand2,
  GitCompareArrows,
  GitMerge,
  Combine,
  Scissors,
  ShieldCheck,
  Calculator,
  Workflow,
  BarChart3,
  Database,
  Clock,
} from 'lucide-react'
import {
  clean,
  restrictToValue,
  getSorts,
  request,
  sizeText,
  n,
  mod,
  mac,
  persist,
  persisted,
  isValidTheme,
  separatorLabel,
  defaultFormat,
  demoViews,
  hasFilters,
  keyFor,
  ops,
  type ColumnStats,
  type Doc,
  type Format,
  type Info,
  type SelectionSummary,
  type Status,
  type Sort,
  type SaveOptions,
  type View,
  type Query,
  type QueryTiming,
  type Prefs,
  type RecentFile,
} from './model'
import {
  Dialog,
  DuplicatesDialog,
  Filters,
  GroupDialog,
  NameDialog,
  Preferences,
  ReplaceDialog,
  SaveDialog,
  Shortcuts,
  SortDialog,
  StatsDialog,
  TransformDialog,
  ColIcon,
} from './controls'
import { ImportDialog } from './ImportDialog'
import { Grid, type GridApi } from './Grid'
import { StructureDialog, type StructureAction } from './Structure'
import { QueryTime } from './QueryTime'
import '@fontsource-variable/inter/index.css'
import './styles.css'

type Modal =
  | 'filters'
  | 'sort'
  | 'replace'
  | 'group'
  | 'duplicates'
  | 'transform'
  | 'compare'
  | 'join'
  | 'concat'
  | 'split'
  | 'audit'
  | 'formula'
  | 'recipe'
  | 'pivot'
  | 'sql'
  | 'settings'
  | 'shortcuts'
  | 'save'
  | 'name'
  | 'goto'
  | 'format'
  | 'rename'
type Menu = 'insert' | 'columns' | 'density' | 'view' | 'file' | 'analyze'
type Notice = { message: string; error?: boolean }
type Task = { label: string; total: number; queryStartedAt?: number }
type Confirmation = { title: string; body: string; action: string; accept: () => void }
const viewColors = ['#da953e', '#5486cf', '#9a72c5', '#22a78c', '#e07186']
const initPrefs: Prefs = { density: 'normal', sample: true, theme: 'light' }
const native = isTauri()
function App() {
  const [discarding, setDiscarding] = useState(false)
  const [recoveryError, setRecoveryError] = useState('')
  const [restoring, setRestoring] = useState(false)
  const pendingViews = useRef(new Map<number, SessionTab>())
  const quitting = useRef(false)
  const [docs, setDocs] = useState<Doc[]>([])
  const [active, setActive] = useState<number>()
  const doc = docs.find((d) => d.id === active)
  const info = doc?.info,
    status = info?.status
  const [prefs, setPrefs] = useState(() => persisted('prefs', initPrefs))
  const [recovery, setRecovery] = useState(() => (prefs.recovery === false ? [] : readSession()))
  // Keep the link to an offline original until the user can reconnect it or discard it.
  const unresolved = useRef(recovery)
  const [recent, setRecent] = useState<RecentFile[]>(() => persisted('recent', []))
  const [collapsed, setCollapsed] = useState(() => persisted('collapsed', false))
  const saveRecent = (next: RecentFile[]) => {
    setRecent(next)
    persist('recent', next)
  }
  const [menu, setMenu] = useState<Menu | null>(null)
  const [modal, setModal] = useState<Modal | null>(null)
  const [previewPath, setPreviewPath] = useState<string | null>(null)
  const [structure, setStructure] = useState<StructureAction | null>(null)
  const [columnStats, setColumnStats] = useState<ColumnStats | null>(null)
  const [selectionSummary, setSelectionSummary] = useState<SelectionSummary | null>(null)
  const [viewIndex, setViewIndex] = useState(0)
  const [filterColumn, setFilterColumn] = useState<number>()
  const [transformCol, setTransformCol] = useState(0)
  const [drag, setDrag] = useState(false)
  const [confirm, ask] = useState<Confirmation | null>(null)
  const [notice, notify] = useState<Notice | null>(null)
  const [opening, isOpening] = useState(0)
  const [tasks, setTasks] = useState<Record<number, Task | undefined>>({})
  const [position, setPosition] = useState(1)
  const [search, setSearch] = useState('')
  const [columnSearch, setColumnSearch] = useState('')
  const [jump, setJump] = useState('')
  const [pendingSearch, setPendingSearch] = useState(false)
  const searchRef = useRef<HTMLInputElement>(null)
  const grid = useRef<GridApi>(null)
  const pendingJump = useRef<{ id: number; row: number } | null>(null)
  const latest = useRef(docs)
  latest.current = docs
  const activeRef = useRef(active)
  activeRef.current = active
  const job = useRef<Record<number, number>>({})
  const loading = useRef(new Set<string>())
  const task = active ? tasks[active] : undefined
  const busy = !!task || !status?.ready || !!status.error
  const rules = doc?.query.groups.flatMap((g) => g.rules) ?? []
  const hasView =
    !!doc && (hasFilters(doc.query) || getSorts(doc).length > 0 || doc.info.status.duplicatesOnly)
  const close = () => setModal(null)
  const error = (message: unknown) => notify({ message: String(message), error: true })
  const patch = (id: number, p: Partial<Doc> | ((d: Doc) => Partial<Doc>)) =>
    setDocs((all) => all.map((d) => (d.id === id ? { ...d, ...(typeof p === 'function' ? p(d) : p) } : d)))
  const update = (p: Partial<Doc>) => {
    if (doc) patch(doc.id, p)
  }
  const updateStatus = (id: number, status: Status) => patch(id, (d) => ({ info: { ...d.info, status } }))
  function switchTo(d: Doc) {
    setPreviewPath(null)
    setStructure(null)
    setColumnStats(null)
    setSelectionSummary(null)
    setActive(d.id)
    setSearch(d.query.search)
    setPendingSearch(false)
    setMenu(null)
    close()
  }
  function dismiss(id: number) {
    const all = latest.current.filter((d) => d.id !== id)
    if (activeRef.current === id) {
      if (all.length) switchTo(all[all.length - 1])
      else {
        setActive(undefined)
        setSearch('')
        setPendingSearch(false)
        setMenu(null)
        setModal(null)
        setPreviewPath(null)
        setStructure(null)
        setColumnStats(null)
        setSelectionSummary(null)
      }
    }
    setDocs((a) => a.filter((d) => d.id !== id))
    setTasks((a) => {
      if (!(id in a)) return a
      const next = { ...a }
      delete next[id]
      return next
    })
    delete job.current[id]
    request('close', { id }).catch(error)
  }
  function confirmClose(d: Doc, accept: () => void) {
    if (!d.info.status.changes || d.saved === d.info.status.revision) {
      accept()
      return
    }
    ask({
      title: '¿Descartar los cambios?',
      body: 'Hay ediciones sin guardar en ' + d.info.name + '. Guarda una copia si quieres conservarlas.',
      action: 'Descartar',
      accept,
    })
  }
  async function open(
    path: string | null,
    format: Format = defaultFormat,
    replaces?: number,
    activate = true,
    recoverToken?: string,
  ) {
    const found = latest.current.find((d) => d.info.path === path)
    if (found && !replaces) {
      if (activate) switchTo(found)
      return found
    }
    const key = path ?? '$sample'
    if (loading.current.has(key)) return
    loading.current.add(key)
    isOpening((v) => v + 1)
    try {
      const { id, info: initialInfo } = await request<{ id: number; info: Info }>('open', {
        path,
        format,
        replace: replaces ?? null,
      })
      const existing = latest.current.find((x) => x.id === id)
      if (existing && !replaces) {
        if (activate) switchTo(existing)
        return existing
      }
      let info = initialInfo
      let recoveryToken: string | undefined
      if (initialInfo.path && !initialInfo.status.error && persisted('prefs', initPrefs).recovery !== false) {
        recoveryToken = recoverToken ?? crypto.randomUUID().replaceAll('-', '')
        try {
          const restored = await request<Info>('recovery', { id, token: recoveryToken, restore: !!recoverToken })
          // Registration alone must preserve the initial reader status and diagnostics.
          if (recoverToken) info = restored
        } catch (e) {
          error(e)
          // A conflicting snapshot is retained under its old name, never overwritten.
          recoveryToken = crypto.randomUUID().replaceAll('-', '')
          try {
            await request('recovery', { id, token: recoveryToken })
          } catch (failure) {
            recoveryToken = undefined
            error('No se pudo activar la recuperación: ' + String(failure))
          }
        }
      }
      const views = persisted<View[]>(keyFor(info), info.path ? [] : demoViews)
      const d: Doc = {
        id,
        recoveryToken,
        info,
        query: clean(),
        sort: null,
        sorts: [],
        order: [],
        frozen: 0,
        views,
        hidden: [],
        widths: {},
        saved: -1,
      }
      setDocs((a) => [...a.filter((x) => x.id !== replaces), d])
      if (info.path) {
        setRecent((prev) => {
          const next = [
            { path: info.path!, name: info.name },
            ...prev.filter((r) => r.path !== info.path),
          ].slice(0, 10)
          persist('recent', next)
          return next
        })
      }
      if (activate) switchTo(d)
      if (replaces) {
        setTasks((a) => {
          if (!(replaces in a)) return a
          const next = { ...a }
          delete next[replaces]
          return next
        })
        delete job.current[replaces]
      }
      return d
    } catch (e) {
      if (!activate) throw e
      error(e)
    } finally {
      isOpening((v) => v - 1)
      loading.current.delete(key)
    }
  }
  async function pick(preview = false) {
    if (!native && !('__TAURI_INTERNALS__' in window)) {
      error('Abre Folio CSV en la aplicación de escritorio para seleccionar archivos.')
      return
    }
    try {
      for (const path of await invoke<string[]>('pick', { preview })) {
        if (!preview) await open(path)
        else {
          const existing = latest.current.find((d) => d.info.path === path)
          if (existing) {
            switchTo(existing)
            show('format')
          } else setPreviewPath(path)
        }
      }
    } catch (e) {
      error(e)
    }
  }
  async function finishQuit() {
    quitting.current = true
    persist('session-v1', unresolved.current)
    try {
      await invoke('quit')
    } catch (e) {
      quitting.current = false
      if (persisted('prefs', initPrefs).recovery !== false)
        persist('session-v1', [...unresolved.current, ...sessionTabs(latest.current, activeRef.current)])
      error(e)
    }
  }
  async function discardSession() {
    if (discarding) return
    setDiscarding(true)
    setRecoveryError('')
    try {
      for (const tab of recovery) {
        if (tab.recoveryToken) await request('discard_recovery', { token: tab.recoveryToken })
      }
      unresolved.current = []
      persist('session-v1', [])
      setRecovery([])
    } catch (e) {
      setRecoveryError(String(e))
    } finally {
      setDiscarding(false)
    }
  }
  async function changePreferences(next: Prefs) {
    setPrefs(next)
    if (next.recovery !== prefs.recovery) {
      try {
        if (next.recovery === false) {
          for (const tab of unresolved.current) {
            if (tab.recoveryToken) await request('discard_recovery', { token: tab.recoveryToken })
          }
          unresolved.current = []
        }
        for (const d of latest.current) {
          if (!d.info.path) continue
          const token = next.recovery === false ? undefined : crypto.randomUUID().replaceAll('-', '')
          await request('recovery', { id: d.id, token: token ?? null })
          patch(d.id, { recoveryToken: token })
        }
      } catch (e) {
        setPrefs(prefs)
        error(e)
      }
    }
  }
  useEffect(() => {
    const warn = (event: Event) => error((event as CustomEvent<string>).detail)
    window.addEventListener('folio-recovery-warning', warn)
    return () => window.removeEventListener('folio-recovery-warning', warn)
  }, [])
  async function restoreSession() {
    setRestoring(true)
    let selected: Doc | undefined
    const missing: SessionTab[] = []
    for (const tab of recovery) {
      const current = latest.current.find((d) => d.info.path === tab.path)
      const d = current ?? (await open(tab.path, tab.format, undefined, true, tab.recoveryToken))
      if (!d) {
        missing.push(tab)
        continue
      }
      if (!current) pendingViews.current.set(d.id, tab)
      if (tab.active || !selected) selected = d
    }
    unresolved.current = missing
    if (missing.length) error('No se pudieron abrir todos los originales. Se conservaron las copias para el próximo inicio.')
    if (selected) switchTo(selected)
    setRecovery([])
    setRestoring(false)
  }
  useEffect(() => {
    if (prefs.recovery === false) {
      persist('session-v1', [])
      return
    }
    if (recovery.length || restoring || quitting.current) return
    for (const [id, tab] of pendingViews.current) {
      const d = docs.find((doc) => doc.id === id)
      if (d && !d.info.status.ready && !d.info.status.error) continue
      pendingViews.current.delete(id)
      if (!d || d.info.status.error || keyFor(d.info) !== tab.schema) continue
      const { order, hidden, frozen, widths, query, sorts } = tab
      patch(id, { order, hidden, frozen, widths })
      if (hasFilters(query) || sorts.length) {
        if (id === active) setSearch(query.search)
        void run(d, query, sorts)
      }
    }
    // Never save cell contents or edits. Leave the prior snapshot intact during indexing.
    if (!pendingViews.current.size) persist('session-v1', [...unresolved.current, ...sessionTabs(docs, active)])
  }, [docs, active, recovery, restoring, prefs.recovery])
  function quitNow() {
    if (latest.current.some((d) => d.info.status.changes && d.saved !== d.info.status.revision))
      ask({
        title: '¿Salir de Folio?',
        body: 'Algunos archivos tienen cambios sin guardar. Si sales, esas ediciones se perderán.',
        action: 'Salir sin guardar',
        accept: () => {
          void finishQuit()
        },
      })
    else void finishQuit()
  }
  useEffect(() => {
    let stopped = false
    const off: Promise<() => void>[] = []
    async function load(initial = false) {
      const paths = await invoke<string[]>('pending')
      if (stopped) return
      if (!paths.length && initial && !recovery.length && prefs.sample) await open(null)
      for (const path of paths) {
        if (!initial || !recovery.some((tab) => tab.path === path)) await open(path)
      }
    }
    if (native) {
      const w = getCurrentWindow()
      off.push(
        w.onDragDropEvent((e) => {
          const p = e.payload
          setDrag(p.type === 'enter' || p.type === 'over')
          if (p.type === 'drop') p.paths.forEach((p) => void open(p))
        }),
        w.onCloseRequested((e) => {
          e.preventDefault()
          quitNow()
        }),
        listen('open-files', () => void load()),
        listen('confirm-quit', quitNow),
      )
      void load(true)
        .catch(error)
        .finally(() => w.show())
    } else if (!recovery.length && prefs.sample && '__TAURI_INTERNALS__' in window) void open(null)
    return () => {
      stopped = true
      off.forEach((p) => p.then((f) => f()))
    }
  }, [])
  useEffect(() => {
    const jump = pendingJump.current
    if (!jump || jump.id !== active) return
    pendingJump.current = null
    const id = requestAnimationFrame(() => grid.current?.reveal(jump.row))
    return () => cancelAnimationFrame(id)
  }, [active])
  useEffect(() => {
    if (native) void getCurrentWindow().setTitle(info ? info.name + ' — Folio CSV' : 'Folio CSV')
  }, [info?.name])
  useEffect(() => {
    persist('prefs', prefs)
    const media = matchMedia('(prefers-color-scheme: dark)')
    function setTheme() {
      const active = isValidTheme(prefs.theme) ? prefs.theme : 'light'
      document.documentElement.dataset.theme =
        active === 'system' ? (media.matches ? 'dark' : 'light') : active
    }
    setTheme()
    media.addEventListener('change', setTheme)
    return () => media.removeEventListener('change', setTheme)
  }, [prefs])
  useEffect(() => {
    persist('collapsed', collapsed)
  }, [collapsed])
  useEffect(() => {
    if (!notice || notice.error) return
    const timer = setTimeout(() => notify(null), 3800)
    return () => clearTimeout(timer)
  }, [notice])
  useEffect(() => {
    if (!menu) return
    const hide = (e: PointerEvent) => {
      if (!(e.target as Element).closest('.popup,.poptrigger')) setMenu(null)
    }
    window.addEventListener('pointerdown', hide)
    return () => window.removeEventListener('pointerdown', hide)
  }, [menu])
  const watch = docs
    .filter((d) => (!d.info.status.ready && !d.info.status.error) || tasks[d.id])
    .map((d) => d.id)
    .join(',')
  useEffect(() => {
    if (!watch) return
    let stale = false
    let timer: ReturnType<typeof setTimeout> | undefined
    async function poll() {
      for (const id of watch.split(',').map(Number)) {
        try {
          const s = await request<Status>('status', { id })
          if (stale) return
          const d = latest.current.find((d) => d.id === id)
          if (!d) continue
          if (s.width !== d.info.columns.length && s.ready) {
            const info = await request<Info>('info', { id })
            if (!stale) changedInfo(d, info)
          } else if (!d.info.status.ready || s.revision === d.info.status.revision) updateStatus(id, s)
        } catch {
          /* Closing an active tab also stops its status requests. */
        }
      }
      if (!stale) timer = setTimeout(poll, 180)
    }
    void poll()
    return () => {
      stale = true
      if (timer) clearTimeout(timer)
    }
  }, [watch])
  function startTask(id: number, label: string, total: number, queryStartedAt?: number) {
    const number = (job.current[id] ?? 0) + 1
    job.current[id] = number
    patch(id, (cur) => ({ info: { ...cur.info, status: { ...cur.info.status, work: 0 } } }))
    setTasks((a) => ({ ...a, [id]: { label, total, queryStartedAt } }))
    return number
  }
  function finishTask(id: number, number: number) {
    if (job.current[id] === number) setTasks((a) => ({ ...a, [id]: undefined }))
  }
  async function run(d: Doc, q: Query, sorts: Sort[]) {
    const { id } = d
    if (!d.info.status.ready) {
      error('El archivo aún se está leyendo.')
      return
    }
    const filtered = hasFilters(q)
    const sorted = sorts.length > 0
    const label: QueryTiming['label'] = filtered ? (sorted ? 'Filtro y orden' : 'Filtro') : 'Orden'
    const activity = filtered
      ? sorted
        ? 'Filtrando y ordenando'
        : 'Filtrando'
      : sorted
        ? 'Ordenando'
        : 'Restableciendo'
    const startedAt = filtered || sorted ? performance.now() : undefined
    const ticket = startTask(id, activity, d.info.status.total, startedAt)
    try {
      const status = await request<Status>('query', { id, query: q, sort: sorts[0] ?? null, sorts })
      if (job.current[id] !== ticket) return
      const timing =
        startedAt === undefined
          ? undefined
          : { label, elapsedMs: performance.now() - startedAt, execution: status.execution }
      patch(id, (cur) => ({
        query: q,
        sort: sorts[0] ?? null,
        sorts,
        timing,
        info: { ...cur.info, status },
        saved: cur.saved === cur.info.status.revision ? status.revision : cur.saved,
      }))
      if (activeRef.current === id) grid.current?.go(0)
    } catch (e) {
      if (job.current[id] === ticket) {
        if (!String(e).includes('cancelada')) error(e)
        const live = latest.current.find((item) => item.id === id)
        if (activeRef.current === id && live && searchRef.current?.value === q.search)
          setSearch(live.query.search)
      }
    } finally {
      finishTask(id, ticket)
    }
  }
  function apply(q: Query, sorts: Sort[] = doc ? getSorts(doc) : []) {
    if (!doc) return
    setPendingSearch(false)
    setMenu(null)
    setSearch(q.search)
    void run(doc, q, sorts)
  }
  useEffect(() => {
    if (!doc || !pendingSearch || !doc.info.status.ready) return
    const t = setTimeout(() => {
      setPendingSearch(false)
      const live = latest.current.find((item) => item.id === doc.id)
      if (live && activeRef.current === live.id) void run(live, { ...live.query, search }, getSorts(live))
    }, 260)
    return () => clearTimeout(t)
  }, [search, active, pendingSearch, doc?.info.status.ready])
  function changedInfo(d: Doc, info: Info, op?: StructureAction) {
    const live = latest.current.find((item) => item.id === d.id) ?? d
    const sameKeys =
      live.info.columnKeys.length === info.columnKeys.length &&
      live.info.columnKeys.every((k, i) => k === info.columnKeys[i])
    const changedSchema = keyFor(info) !== keyFor(live.info) || !sameKeys
    const prevSorts = getSorts(live)
    const nextSorts = getSorts(info)
    const reset =
      (hasFilters(live.query) || prevSorts.length > 0) && !hasFilters(info.query) && nextSorts.length === 0
    const next: Partial<Doc> = {
      info,
      query: info.query.mode ? info.query : { ...info.query, mode: 'all' },
      sort: nextSorts[0] ?? null,
      sorts: nextSorts,
      timing: reset ? undefined : live.timing,
    }
    if (changedSchema) {
      const ids = new Map(info.columnKeys.map((key, i) => [key, i]))
      const map = (i: number) => ids.get(live.info.columnKeys[i]) ?? -1
      next.hidden = live.hidden.map(map).filter((i) => i >= 0)
      if (next.hidden.length === info.columns.length) next.hidden = []
      const mappedOrder = live.order.map(map).filter((i) => i >= 0)
      next.order = live.order.length
        ? [...mappedOrder, ...info.columns.map((_, i) => i).filter((i) => !mappedOrder.includes(i))]
        : []
      next.frozen = Math.min(live.frozen, Math.max(0, info.columns.length - next.hidden.length - 1))
      next.widths = Object.fromEntries(
        Object.entries(live.widths)
          .map(([i, w]) => [map(Number(i)), w])
          .filter(([i]) => i >= 0),
      )
      const migrated = live.views
        .map((v) => {
          const vSorts = getSorts(v).map((s) => ({ ...s, column: map(s.column) }))
          return {
            ...v,
            query: {
              ...v.query,
              groups: v.query.groups.map((g) => ({
                ...g,
                rules: g.rules.map((r) => ({ ...r, column: map(r.column) })),
              })),
            },
            sort: vSorts[0] ?? null,
            sorts: vSorts,
          }
        })
        .filter(
          (v) =>
            v.sorts.every((s) => s.column >= 0) &&
            v.query.groups.every((g) => g.rules.every((r) => r.column >= 0)),
        )
      next.views = persisted<View[]>(
        keyFor(info),
        !info.path && info.columnKeys.every((k, i) => i === k) && info.columns.length === 8
          ? demoViews
          : migrated,
      )
    }
    patch(d.id, next)
    if (activeRef.current !== d.id) return
    // A history or schema request may finish after a new search was typed.
    if (searchRef.current?.value === live.query.search) {
      setPendingSearch(false)
      setSearch(info.query.search)
    }
    if (reset) notify({ message: 'Se ha restablecido la vista al cambiar las columnas.' })
    if (op?.kind === 'add_row' && info.status.count === d.info.status.count)
      notify({ message: 'Fila añadida. El filtro actual la deja fuera de la vista.' })
    requestAnimationFrame(() => {
      if (activeRef.current !== d.id) return
      if (reset) grid.current?.go(0)
      else if (op?.kind === 'add_row' && !hasFilters(info.query) && getSorts(info).length === 0)
        grid.current?.reveal(op.at, undefined)
      else if (op?.kind === 'add_column') grid.current?.reveal(undefined, op.at)
      else if (op || changedSchema || info.status.total !== d.info.status.total)
        grid.current?.resetSelection()
    })
  }
  async function change(action: 'edit' | 'history' | 'edit_row', params: object) {
    if (!doc || task) return
    const { id } = doc
    try {
      if (action === 'history') changedInfo(doc, await request<Info>(action, { id, ...params }))
      else updateStatus(id, await request<Status>(action, { id, ...params }))
    } catch (e) {
      error(e)
    }
  }
  async function commitStructure(op: StructureAction) {
    if (!doc || busy) return
    const { id } = doc
    if (op.kind === 'edit_row') {
      const values = (op.values ?? []).map((value, i) => [i, value])
      updateStatus(id, await request<Status>('edit_row', { id, row: op.at, values }))
    } else {
      const info = await request<Info>('structure', { id, change: op })
      changedInfo(doc, info, op)
    }
  }
  async function manage(op: StructureAction) {
    if (!doc || busy) return
    setMenu(null)
    if (op.kind === 'remove_column' || op.kind === 'remove_row') {
      const col = op.kind === 'remove_column'
      const reset =
        col &&
        (doc.query.search ||
          getSorts(doc).some((s) => s.column === op.at) ||
          rules.some((r) => r.column === op.at))
      ask({
        title: col ? '¿Eliminar columna?' : '¿Eliminar la fila ' + n(op.at + 1) + '?',
        body:
          (col
            ? 'Se quitará «' + doc.info.columns[op.at].name + '» y todos sus valores del archivo completo.'
            : 'Se quitarán todos los datos de esta fila.') +
          (reset ? ' La vista actual se restablecerá.' : '') +
          ' Puedes deshacer esta acción. El CSV original se conserva.',
        action: col ? 'Eliminar columna' : 'Eliminar fila',
        accept: () => {
          void commitStructure(op).catch(error)
        },
      })
      return
    }
    try {
      if (op.kind === 'edit_row')
        op = { ...op, values: await request<string[]>('row_values', { id: doc.id, row: op.at }) }
      if (activeRef.current === doc.id) setStructure(op)
    } catch (e) {
      error(e)
    }
  }
  async function save(options: SaveOptions) {
    if (!doc || busy) return
    const { id, info, hidden } = doc
    const { filtered, bom, onlyVisible, format } = options
    const ticket = startTask(id, 'Guardando', filtered ? info.status.count : info.status.total)
    try {
      await request('check_source', { id })
      const ext =
        format === 'xlsx'
          ? '.xlsx'
          : format === 'json'
            ? '.json'
            : format === 'jsonl'
              ? '.jsonl'
              : format === 'tsv' || info.format.separator === '\t'
                ? '.tsv'
                : '.csv'
      const name =
        info.name.replace(/\.gz$/i, '').replace(/\.[^.]*$/, '') + (filtered ? '-vista' : '-copia') + ext
      const visualOrder =
        doc.order.length > 0
          ? [
              ...doc.order.filter((i) => i >= 0 && i < info.columns.length),
              ...info.columns.map((_, i) => i).filter((i) => !doc.order.includes(i)),
            ]
          : info.columns.map((_, i) => i)
      const columns =
        onlyVisible && (hidden.length > 0 || doc.order.length > 0)
          ? visualOrder.filter((i) => !hidden.includes(i))
          : null
      const path = await invoke<string | null>('export', { id, name, filtered, bom, columns, format })
      if (path) {
        if (!filtered && format === 'csv' && !columns)
          patch(id, { saved: info.status.revision })
        notify({ message: 'Copia guardada en ' + path })
      }
    } catch (e) {
      if (!String(e).includes('cancelada')) error(e)
    } finally {
      finishTask(id, ticket)
    }
  }
  async function inspectColumn(column: number) {
    if (!doc || busy) return
    const { id, info } = doc
    const ticket = startTask(id, 'Calculando estadísticas', info.status.total)
    try {
      const result = await request<ColumnStats>('stats', { id, column })
      if (job.current[id] === ticket && activeRef.current === id) setColumnStats(result)
    } catch (e) {
      if (job.current[id] === ticket && !String(e).includes('cancelada')) error(e)
    } finally {
      finishTask(id, ticket)
    }
  }
  function setViews(views: View[]) {
    if (doc) {
      persist(keyFor(doc.info), views)
      update({ views })
    }
  }
  function show(m: Modal) {
    setFilterColumn(undefined)
    setMenu(null)
    setModal(m)
  }
  function toggle(m: Menu) {
    setColumnSearch('')
    setMenu(menu === m ? null : m)
  }
  const keyHandler = useRef<(e: KeyboardEvent) => void>(() => {})
  keyHandler.current = (e: KeyboardEvent) => {
    if (recovery.length || restoring || confirm || modal || structure || previewPath || columnStats) return
    if (e.key === 'Escape') {
      setMenu(null)
      return
    }
    if (!e.metaKey && !e.ctrlKey) return
    const k = e.key.toLowerCase(),
      text = e.target instanceof Element && e.target.matches('input, textarea')
    if (k === 'o') {
      e.preventDefault()
      void pick(e.shiftKey)
    } else if (k === 'f' && doc) {
      e.preventDefault()
      if (e.shiftKey && !busy) show('filters')
      else {
        searchRef.current?.focus()
        searchRef.current?.select()
      }
    } else if (!text && k === 'h' && doc && !busy) {
      e.preventDefault()
      show('replace')
    } else if (!text && k === 'g' && doc && doc.info.status.count) {
      e.preventDefault()
      setJump('')
      show('goto')
    } else if (k === 's' && !busy) {
      e.preventDefault()
      show('save')
    } else if (!text && (k === 'z' || k === 'y') && doc && !busy) {
      e.preventDefault()
      void change('history', { redo: e.shiftKey || k === 'y' })
    } else if (k === ',') {
      e.preventDefault()
      show('settings')
    }
  }
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => keyHandler.current(e)
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])
  const color = active ? viewColors[viewIndex % viewColors.length] : ''
  const progress = task ? Math.min(1, (status?.work ?? 0) / Math.max(1, task.total)) : (status?.progress ?? 0)
  const isMac = mac && native
  const menuView = doc?.views[viewIndex]
  return (
    <div className={'app' + (collapsed ? ' collapsed' : '') + (isMac ? ' mac' : '')}>
      <aside>
        <div className="dragbar" data-tauri-drag-region="">
          <button className="icon panelbtn" title="Ocultar panel lateral" onClick={() => setCollapsed(true)}>
            <PanelLeft />
          </button>
        </div>
        <div className="brand" data-tauri-drag-region="">
          <img src="/folio.svg" alt="" />
          Folio<span>CSV</span>
        </div>
        <div className="openactions">
          <button className="open btn primary" onClick={() => pick()}>
            <FolderOpen />
            Abrir archivo<kbd>{mod} O</kbd>
          </button>
          <button
            className="btn primary previewopen"
            title={'Abrir con vista previa (' + mod + ' ⇧ O)'}
            aria-label="Abrir con vista previa"
            onClick={() => pick(true)}
          >
            <FileSearch />
          </button>
        </div>
        <div className="sidescroll">
          <section>
            <div className="sidehead">
              Archivos abiertos<span>{docs.length}</span>
            </div>
            {docs.map((d) => (
              <div key={d.id} className={'sideitem file' + (d.id === active ? ' current' : '')}>
                <button
                  className="sideentry"
                  title={d.info.path ?? 'Archivo de ejemplo'}
                  onClick={() => switchTo(d)}
                >
                  <FileSpreadsheet />
                  <span className="ellipsis">{d.info.name}</span>
                  {!!d.info.status.changes && d.saved !== d.info.status.revision && <i className="dot" />}
                </button>
                <button
                  className="tiny"
                  title={'Cerrar ' + d.info.name}
                  onClick={() => confirmClose(d, () => dismiss(d.id))}
                >
                  <X />
                </button>
              </div>
            ))}
            {!docs.length && <p className="sidehint">Sin archivos abiertos</p>}
          </section>
          {recent.length > 0 && (
            <section className="recentlist">
              <div className="sidehead">
                Recientes
                <button
                  type="button"
                  className="link"
                  style={{ fontSize: 11, fontWeight: 500 }}
                  onClick={() => saveRecent([])}
                >
                  Limpiar
                </button>
              </div>
              {recent.map((r) => (
                <div key={r.path} className="sideitem file">
                  <button className="sideentry" title={r.path} onClick={() => void open(r.path)}>
                    <Clock />
                    <span className="ellipsis">{r.name}</span>
                  </button>
                  <button
                    className="tiny"
                    title={'Quitar ' + r.name + ' de recientes'}
                    onClick={() => saveRecent(recent.filter((x) => x.path !== r.path))}
                  >
                    <X />
                  </button>
                </div>
              ))}
            </section>
          )}
          {doc && (
            <section>
              <div className="sidehead">
                Vistas guardadas
                <button className="tiny" title="Guardar vista" onClick={() => show('name')}>
                  <Plus />
                </button>
              </div>
              <div className={'sideitem' + (!hasView ? ' chosen' : '')}>
                <button className="sideentry" disabled={busy} onClick={() => apply(clean(), [])}>
                  <Table2 />
                  Todas las filas
                </button>
              </div>
              {doc.views.map((v, i) => (
                <div
                  className={
                    'sideitem' +
                    (JSON.stringify([v.query, getSorts(v)]) === JSON.stringify([doc.query, getSorts(doc)])
                      ? ' chosen'
                      : '')
                  }
                  key={i}
                >
                  <button
                    className="sideentry"
                    disabled={busy}
                    title={v.name}
                    onClick={() => apply(v.query, getSorts(v))}
                  >
                    <Bookmark style={{ color: viewColors[i % viewColors.length] }} fill="currentColor" />
                    <span className="ellipsis">{v.name}</span>
                  </button>
                  <button
                    title={'Opciones de ' + v.name}
                    className="tiny poptrigger"
                    onClick={() => {
                      setViewIndex(i)
                      toggle('view')
                    }}
                  >
                    <Ellipsis />
                  </button>
                  {menu === 'view' && viewIndex === i && (
                    <div className="popup viewmenu" onClick={() => setMenu(null)}>
                      <button onClick={() => show('rename')}>
                        <Bookmark style={{ color }} />
                        Renombrar
                      </button>
                      <button
                        onClick={() =>
                          ask({
                            title: '¿Eliminar vista?',
                            body: v.name,
                            action: 'Eliminar',
                            accept: () => setViews(doc.views.filter((_, idx) => idx !== i)),
                          })
                        }
                      >
                        <Trash2 />
                        Eliminar vista
                      </button>
                    </div>
                  )}
                </div>
              ))}
              {doc.views.length === 0 && (
                <button className="saveview" onClick={() => show('name')}>
                  <BookmarkPlus />
                  Guardar vista actual
                </button>
              )}
            </section>
          )}
        </div>
        <div className="sidebottom">
          <button onClick={() => show('shortcuts')}>
            <Keyboard />
            Atajos de teclado
          </button>
          <button onClick={() => show('settings')}>
            <Settings2 />
            Preferencias
          </button>
        </div>
      </aside>
      <main>
        {collapsed && (
          <div className="collapsedbar" data-tauri-drag-region="">
            <button title="Mostrar panel lateral" className="icon" onClick={() => setCollapsed(false)}>
              <PanelLeft />
            </button>
            <button className="link" onClick={() => pick()}>
              <FolderOpen />
              Abrir archivo
            </button>
          </div>
        )}
        {doc && info && status ? (
          <>
            <div className="dochead" data-tauri-drag-region="">
              <div className="titleblock" data-tauri-drag-region="">
                <div className="filename" data-tauri-drag-region="">
                  <h1 title={info.path ?? info.name} className="ellipsis">
                    {info.name}
                  </h1>
                  {!info.path && <span className="sample">Ejemplo</span>}
                  {!!status.changes && (
                    <span className="changedlabel">
                      {doc.saved === status.revision
                        ? 'Copia guardada'
                        : n(status.changes) + (status.changes === 1 ? ' cambio' : ' cambios')}
                    </span>
                  )}
                </div>
                <div className="subline" data-tauri-drag-region="">
                  {n(status.total)} filas
                  <i />
                  {n(info.columns.length)} columnas
                  <i />
                  {sizeText(info.size)}
                </div>
              </div>
              <div className="headtools">
                <button
                  className="icon"
                  disabled={!status.undo || !!task}
                  title={'Deshacer (' + mod + ' Z)'}
                  onClick={() => change('history', { redo: false })}
                >
                  <Undo2 />
                </button>
                <button
                  className="icon"
                  disabled={!status.redo || !!task}
                  title="Rehacer"
                  onClick={() => change('history', { redo: true })}
                >
                  <Redo2 />
                </button>
                <em />
                <button className="btn export" disabled={busy} onClick={() => show('save')}>
                  <ArrowUpFromLine />
                  Guardar como
                </button>
                <button
                  className="icon poptrigger"
                  title="Opciones de archivo"
                  onClick={() => toggle('file')}
                >
                  <Ellipsis />
                </button>
                {menu === 'file' && (
                  <div className="popup filemenu" onClick={() => setMenu(null)}>
                    <button onClick={() => show('format')} disabled={!!task}>
                      <SlidersHorizontal />
                      Opciones de lectura
                    </button>
                    <button
                      disabled={busy}
                      onClick={() => save({ filtered: true, bom: false, onlyVisible: false, format: 'csv' })}
                    >
                      <FileDown />
                      Exportar vista en CSV
                    </button>
                    <hr />
                    <button onClick={() => confirmClose(doc, () => dismiss(doc.id))}>
                      <X />
                      Cerrar archivo
                    </button>
                  </div>
                )}
              </div>
            </div>
            <div className="toolbar">
              <div className="searchbox">
                <Search />
                <input
                  placeholder="Buscar en la tabla…"
                  aria-label="Buscar en la tabla"
                  ref={searchRef}
                  value={search}
                  onChange={(e) => {
                    setSearch(e.target.value)
                    setPendingSearch(true)
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Escape') {
                      if (search) {
                        setSearch('')
                        setPendingSearch(true)
                      }
                      e.currentTarget.blur()
                    }
                  }}
                />
                {search ? (
                  <>
                    <button
                      title="Distinguir mayúsculas"
                      className={'tiny' + (doc.query.caseSensitive ? ' on' : '')}
                      onClick={() => apply({ ...doc.query, caseSensitive: !doc.query.caseSensitive, search })}
                    >
                      <CaseSensitive />
                    </button>
                    <button
                      className="tiny"
                      title="Borrar búsqueda"
                      onClick={() => apply({ ...doc.query, search: '' })}
                    >
                      <X />
                    </button>
                  </>
                ) : (
                  <kbd>{mod} F</kbd>
                )}
              </div>
              <button
                className={'btn' + (rules.length ? ' on' : '')}
                onClick={() => show('filters')}
                disabled={busy}
              >
                <ListFilter />
                Filtros{rules.length > 0 && <strong>{rules.length}</strong>}
              </button>
              <button
                className={'btn tooltext' + (getSorts(doc).length > 0 ? ' on' : '')}
                disabled={busy}
                title="Ordenar"
                onClick={() => show('sort')}
              >
                <ArrowDownUp />
                <span>Ordenar</span>
                {getSorts(doc).length > 1 && <strong>{getSorts(doc).length}</strong>}
              </button>
              <button
                className="btn tooltext"
                disabled={busy}
                title={'Buscar y reemplazar (' + mod + ' H)'}
                onClick={() => show('replace')}
              >
                <ReplaceAll />
                <span>Reemplazar</span>
              </button>
              <div className="addwrap">
                <button
                  className={'btn poptrigger tooltext' + (menu === 'analyze' ? ' on' : '')}
                  title="Analizar"
                  aria-label="Analizar"
                  aria-expanded={menu === 'analyze'}
                  disabled={busy}
                  onClick={() => toggle('analyze')}
                >
                  <Layers />
                  <span>Analizar</span>
                  <ChevronDown />
                </button>
                {menu === 'analyze' && (
                  <div className="popup analyzemenu" onClick={() => setMenu(null)}>
                    <button onClick={() => show('group')}>
                      <Layers />
                      Agrupar por…
                    </button>
                    <button onClick={() => show('duplicates')}>
                      <Copy />
                      Buscar duplicados…
                    </button>
                    <button
                      onClick={() => {
                        setTransformCol(0)
                        show('transform')
                      }}
                    >
                      <Wand2 />
                      Transformar columna…
                    </button>
                    <hr />
                    <button onClick={() => show('compare')}>
                      <GitCompareArrows />
                      Comparar con otro archivo…
                    </button>
                    <hr />
                    <button onClick={() => show('join')}>
                      <GitMerge />
                      Combinar (JOIN)…
                    </button>
                    <button onClick={() => show('concat')}>
                      <Combine />
                      Unir archivos…
                    </button>
                    <button onClick={() => show('split')}>
                      <Scissors />
                      Dividir archivo…
                    </button>
                    <hr />
                    <button onClick={() => show('audit')}>
                      <ShieldCheck />
                      Auditoría y calidad…
                    </button>
                    <button onClick={() => show('formula')}>
                      <Calculator />
                      Fórmulas y columnas…
                    </button>
                    <button onClick={() => show('recipe')}>
                      <Workflow />
                      Automatización y recetas…
                    </button>
                    <button onClick={() => show('pivot')}>
                      <BarChart3 />
                      Tablas dinámicas y gráficos…
                    </button>
                    <hr />
                    <button onClick={() => show('sql')}>
                      <Database />
                      Consola SQL…
                    </button>
                  </div>
                )}
              </div>
              <div className="grow" />
              <div className="addwrap">
                <button
                  className={'btn poptrigger tooltext additem' + (menu === 'insert' ? ' on' : '')}
                  title="Añadir"
                  aria-label="Añadir"
                  aria-expanded={menu === 'insert'}
                  disabled={busy}
                  onClick={() => toggle('insert')}
                >
                  <Plus />
                  <span>Añadir</span>
                  <ChevronDown />
                </button>
                {menu === 'insert' && (
                  <div className="popup addmenu">
                    <button onClick={() => manage({ kind: 'add_row', at: status.total })}>
                      <Rows3 />
                      Añadir fila
                    </button>
                    <button onClick={() => manage({ kind: 'add_column', at: info.columns.length })}>
                      <Columns3 />
                      Añadir columna
                    </button>
                  </div>
                )}
              </div>
              <button
                className={'btn poptrigger tooltext' + (menu === 'columns' || doc.hidden.length ? ' on' : '')}
                title="Columnas"
                onClick={() => toggle('columns')}
              >
                <Columns3 />
                <span>Columnas</span>
                {!!doc.hidden.length && <strong>{info.columns.length - doc.hidden.length}</strong>}
              </button>
              <button
                className="btn poptrigger density"
                title="Altura de filas"
                onClick={() => toggle('density')}
              >
                <Rows3 />
                <ChevronDown />
              </button>
              {menu === 'columns' && (
                <div className="popup columns">
                  <div className="pophead">
                    Columnas visibles
                    <button className="link" onClick={() => update({ hidden: [] })}>
                      Todas
                    </button>
                  </div>
                  <input
                    placeholder="Buscar columna…"
                    value={columnSearch}
                    onChange={(e) => setColumnSearch(e.target.value)}
                  />
                  <button
                    disabled={busy}
                    onClick={() => manage({ kind: 'add_column', at: info.columns.length })}
                  >
                    <Plus />
                    Añadir columna
                  </button>
                  <div className="colscroll">
                    {info.columns.map(
                      (c, i) =>
                        c.name.toLowerCase().includes(columnSearch.toLowerCase()) && (
                          <label key={i} className="check">
                            <input
                              type="checkbox"
                              checked={!doc.hidden.includes(i)}
                              disabled={
                                doc.hidden.length === info.columns.length - 1 && !doc.hidden.includes(i)
                              }
                              onChange={(e) =>
                                update({
                                  hidden: e.target.checked
                                    ? doc.hidden.filter((v) => v !== i)
                                    : [...doc.hidden, i],
                                })
                              }
                            />
                            <ColIcon kind={c.kind} />
                            <span className="ellipsis">{c.name}</span>
                          </label>
                        ),
                    )}
                  </div>
                </div>
              )}
              {menu === 'density' && (
                <div className="popup densitymenu">
                  <div className="pophead">Altura de las filas</div>
                  {(['compact', 'normal', 'wide'] as const).map((density, i) => (
                    <button
                      key={i}
                      onClick={() => {
                        setPrefs({ ...prefs, density })
                        setMenu(null)
                      }}
                    >
                      {['Compacta', 'Normal', 'Amplia'][i]}
                      {density === prefs.density && <Check />}
                    </button>
                  ))}
                </div>
              )}
            </div>
            {(status.duplicatesOnly || rules.length > 0 || getSorts(doc).length > 0) && (
              <div className="activebar">
                {status.duplicatesOnly && (
                  <button
                    className="chip"
                    onClick={() => apply(doc.query)}
                    title="Volver a la vista anterior"
                  >
                    Solo duplicados <X />
                  </button>
                )}
                {rules.length > 0 && (
                  <button className="chip" onClick={() => show('filters')}>
                    <ListFilter />
                    <span className="ellipsis">
                      {rules.length === 1
                        ? [
                            info.columns[rules[0].column]?.name,
                            ops[rules[0].op],
                            rules[0].value,
                            rules[0].op === 'between' ? ' y ' + rules[0].value2 : '',
                          ].join(' ')
                        : rules.length +
                          ' condiciones en ' +
                          doc.query.groups.length +
                          (doc.query.groups.length === 1 ? ' grupo' : ' grupos')}
                    </span>
                  </button>
                )}
                {getSorts(doc).length > 0 && (
                  <button className="chip" onClick={() => show('sort')}>
                    <ArrowDownUp />
                    <span className="ellipsis">
                      {getSorts(doc)
                        .map((s) => `${info.columns[s.column]?.name} ${s.desc ? '↓' : '↑'}`)
                        .join(' · ')}
                    </span>
                  </button>
                )}
                <button className="link" onClick={() => apply({ ...clean(), search: doc.query.search }, [])}>
                  Limpiar
                </button>
                <span className="grow" />
                <button className="link" onClick={() => show('name')}>
                  <BookmarkPlus />
                  Guardar vista
                </button>
              </div>
            )}
            {(task || !status.ready || status.error) && (
              <div className={'workline' + (status.error ? ' error' : '')}>
                {status.error ? (
                  <>
                    <AlertTriangle />
                    {status.error}
                    <button className="link" onClick={() => show('format')}>
                      Opciones de lectura
                    </button>
                  </>
                ) : (
                  <>
                    <LoaderCircle className="spin" />
                    {task?.label ?? 'Leyendo archivo'}… {Math.round(progress * 100)} %
                    <progress value={progress} max={1} />
                    <button
                      className="link"
                      onClick={() =>
                        task ? request('cancel', { id: doc.id }) : confirmClose(doc, () => dismiss(doc.id))
                      }
                    >
                      Cancelar
                    </button>
                  </>
                )}
              </div>
            )}
            <Grid
              key={doc.id}
              doc={doc}
              api={grid}
              density={prefs.density}
              busy={!!task || !status.ready || !!status.error}
              position={setPosition}
              patch={update}
              manage={manage}
              editFields={(row, values) => change('edit_row', { row, values })}
              report={error}
              edit={(row, column, value) => change('edit', { row, column, value })}
              sort={(s) => apply(doc.query, s)}
              filter={(column) => {
                setFilterColumn(column)
                setModal('filters')
              }}
              stats={(column) => void inspectColumn(column)}
              onTransform={(column) => {
                setTransformCol(column)
                setModal('transform')
              }}
              onCopied={(message) => notify({ message })}
              onSummary={setSelectionSummary}
              clear={() => apply(clean(), [])}
            />
            <div className="statusbar">
              <span className="resultcount">
                <i className={'dot' + (status.error ? ' alert' : '')} />
                {n(status.count)}{' '}
                {hasFilters(doc.query) || status.duplicatesOnly ? 'de ' + n(status.total) + ' ' : ''}filas
              </span>
              {selectionSummary && (
                <>
                  <em />
                  <span
                    className="selsummary"
                    role="status"
                    title={
                      selectionSummary.numericCount > 0
                        ? `Suma: ${formatExactNumber(selectionSummary.sum)} · Media: ${formatExactNumber(selectionSummary.avg)}`
                        : undefined
                    }
                  >
                    {n(selectionSummary.cells)} celdas
                    {selectionSummary.numericCount > 0
                      ? ` · Suma ${formatDecimal(selectionSummary.sum)} · Media ${formatDecimal(selectionSummary.avg)}`
                      : ` · ${n(selectionSummary.nonEmpty)} con valor`}
                    {selectionSummary.partial ? ' (parcial)' : ''}
                  </span>
                </>
              )}
              <QueryTime startedAt={task?.queryStartedAt} timing={doc.timing} />
              <em />
              <button
                disabled={!status.count}
                title={'Ir a fila (' + mod + ' G)'}
                onClick={() => {
                  setJump('')
                  show('goto')
                }}
              >
                <CornerDownRight />
                Fila {n(position)}
                <ChevronDown />
              </button>
              <span className="grow" />
              <button title="Cambiar opciones de lectura" disabled={!!task} onClick={() => show('format')}>
                {info.format.encoding}
                <span className="separator-info">
                  <em />
                  <span className="ellipsis" title={separatorLabel(info.format)}>
                    {separatorLabel(info.format)}
                  </span>
                </span>
                <ChevronDown />
              </button>
            </div>
          </>
        ) : (
          <div className="empty" data-tauri-drag-region="">
            <div className="emptylogo">
              <FileUp />
            </div>
            <h1>{opening ? 'Abriendo archivo…' : 'Abre un archivo CSV'}</h1>
            <p>
              Arrastra aquí un CSV, TSV, JSON, Excel (.xlsx), Parquet o .gz para explorar y editar sus datos.
            </p>
            <button className="btn primary" onClick={() => pick()}>
              <FolderOpen />
              Seleccionar archivo
            </button>
            {!opening && (
              <button className="link" onClick={() => open(null)}>
                Probar con un ejemplo
                <ArrowRight />
              </button>
            )}
            {recent.length > 0 && !opening && (
              <div className="emptyrecent">
                <div className="sidehead">Recientes</div>
                {recent.slice(0, 5).map((r) => (
                  <button
                    key={r.path}
                    type="button"
                    className="link"
                    title={r.path}
                    onClick={() => void open(r.path)}
                  >
                    <Clock />
                    <span className="ellipsis">{r.name}</span>
                  </button>
                ))}
              </div>
            )}
            <span className="local">
              <HardDrive />
              Los datos se procesan en tu equipo.
            </span>
          </div>
        )}
      </main>
      {drag && (
        <div className="drop">
          <FolderOpen />
          Suelta los archivos para abrirlos
        </div>
      )}
      {opening > 0 && !notice && (
        <div className="toast" role="status">
          <LoaderCircle className="spin" aria-hidden="true" />
          <span>{opening === 1 ? 'Abriendo archivo…' : 'Abriendo archivos…'}</span>
          <button className="btn" onClick={() => void request('cancel_opening').catch(error)}>
            {opening === 1 ? 'Cancelar apertura' : 'Cancelar aperturas'}
          </button>
        </div>
      )}
      {notice && (
        <div role="alert" className={'toast' + (notice.error ? ' error' : '')}>
          {notice.error ? <AlertTriangle /> : <CheckCircle2 />}
          <span>{notice.message}</span>
          <button aria-label="Cerrar aviso" className="tiny" onClick={() => notify(null)}>
            <X />
          </button>
        </div>
      )}
      {previewPath && (
        <ImportDialog
          path={previewPath}
          format={defaultFormat}
          opening
          close={() => setPreviewPath(null)}
          apply={(format) => open(previewPath, format)}
        />
      )}
      {doc && info && status && (
        <>
          {structure && (
            <StructureDialog
              action={structure}
              doc={doc}
              submit={commitStructure}
              close={() => setStructure(null)}
            />
          )}
          {modal === 'filters' && (
            <Filters
              id={doc.id}
              columns={info.columns}
              query={doc.query}
              column={filterColumn}
              close={close}
              apply={(q) => apply(q)}
            />
          )}
          {modal === 'sort' && (
            <SortDialog
              cols={info.columns}
              sorts={getSorts(doc)}
              apply={(s) => apply(doc.query, s)}
              close={close}
            />
          )}
          {modal === 'replace' && (
            <ReplaceDialog
              id={doc.id}
              cols={info.columns}
              hasFilter={hasFilters(doc.query) || status.duplicatesOnly}
              close={close}
              onApplied={(res) => {
                if (res.status) updateStatus(doc.id, res.status)
                notify({
                  message: `Reemplazadas ${n(res.matches)} coincidencias en ${n(res.cells)} ${res.cells === 1 ? 'celda' : 'celdas'} (${n(res.rows)} ${res.rows === 1 ? 'fila' : 'filas'}).`,
                })
              }}
            />
          )}
          {modal === 'group' && (
            <GroupDialog
              id={doc.id}
              cols={info.columns}
              hasFilter={hasFilters(doc.query) || status.duplicatesOnly}
              close={close}
              filterValue={(col, value, filtered) =>
                apply(restrictToValue(filtered ? doc.query : clean(), col, value))
              }
            />
          )}
          {modal === 'duplicates' && (
            <DuplicatesDialog
              id={doc.id}
              cols={info.columns}
              hasFilter={hasView}
              close={close}
              onApplied={(mode, res) => {
                if (res.status) updateStatus(doc.id, res.status)
                notify({
                  message:
                    mode === 'filter'
                      ? `Mostrando ${n(res.duplicateRows)} filas en ${n(res.duplicateGroups)} grupos duplicados.`
                      : `Eliminadas ${n(res.redundantRows)} filas duplicadas (conservando la primera aparición).`,
                })
              }}
            />
          )}
          {modal === 'transform' && (
            <TransformDialog
              id={doc.id}
              cols={info.columns}
              initialColumn={Math.min(transformCol, Math.max(0, info.columns.length - 1))}
              hasFilter={hasFilters(doc.query) || status.duplicatesOnly}
              close={close}
              onApplied={(_, columnName, res) => {
                if (res.status) updateStatus(doc.id, res.status)
                notify({
                  message: `Transformadas ${n(res.cells)} ${res.cells === 1 ? 'celda' : 'celdas'} en «${columnName}» (${n(res.rows)} ${res.rows === 1 ? 'fila' : 'filas'}).`,
                })
              }}
            />
          )}
          {modal === 'compare' && (
            <CompareDialog
              doc={doc}
              docs={docs}
              onPickOther={async () => {
                const [path] = await invoke<string[]>('pick', { preview: true })
                if (path) return open(path, defaultFormat, undefined, false)
              }}
              onJump={(docId, rowZeroBased) => {
                const target = latest.current.find((d) => d.id === docId)
                close()
                if (!target) return
                const filtered =
                  hasFilters(target.query) ||
                  getSorts(target).length > 0 ||
                  target.info.status.duplicatesOnly
                if (filtered) {
                  if (target.id !== activeRef.current) switchTo(target)
                  notify({
                    message:
                      'Quita los filtros o la ordenación para ir a la fila exacta #' +
                      n(rowZeroBased + 1) +
                      '.',
                  })
                  return
                }
                if (target.id === activeRef.current) {
                  grid.current?.reveal(rowZeroBased)
                } else {
                  pendingJump.current = { id: target.id, row: rowZeroBased }
                  switchTo(target)
                }
              }}
              close={close}
            />
          )}
          {modal === 'audit' && (
            <AuditDialog
              doc={doc}
              hasView={hasView}
              onJump={(docId, rowZeroBased, inActiveView) => {
                const target = latest.current.find((d) => d.id === docId)
                close()
                if (!target) return
                const filtered =
                  hasFilters(target.query) ||
                  getSorts(target).length > 0 ||
                  target.info.status.duplicatesOnly
                if (filtered && !inActiveView) {
                  notify({
                    message:
                      'Quita los filtros o la ordenación para ir a la fila exacta #' +
                      n(rowZeroBased + 1) +
                      '.',
                  })
                  return
                }
                grid.current?.reveal(rowZeroBased)
              }}
              onFilterEmpty={(column, inActiveView) => {
                close()
                apply(restrictToValue(inActiveView ? doc.query : clean(), column, ''))
              }}
              close={close}
            />
          )}
          {modal === 'join' && (
            <JoinDialog
              doc={doc}
              docs={docs}
              onPickOther={() => void pick()}
              onOpenResult={(path) => void open(path)}
              close={close}
            />
          )}
          {modal === 'concat' && (
            <ConcatDialog
              docs={docs}
              onPickOther={() => void pick()}
              onOpenResult={(path) => void open(path)}
              close={close}
            />
          )}
          {modal === 'split' && <SplitDialog doc={doc} hasView={hasView} close={close} />}
          {modal === 'formula' && (
            <FormulaDialog
              doc={doc}
              hasView={hasView}
              onApplied={(info, message) => {
                changedInfo(doc, info)
                notify({ message })
              }}
              close={close}
            />
          )}
          {modal === 'recipe' && (
            <RecipeDialog
              doc={doc}
              docs={docs}
              onApplied={(info, message) => {
                changedInfo(doc, info)
                notify({ message })
              }}
              close={close}
            />
          )}
          {modal === 'pivot' && (
            <PivotChartDialog
              doc={doc}
              hasView={hasView}
              onFilterCategory={(col, val, filteredScope) => {
                close()
                apply(restrictToValue(filteredScope ? doc.query : clean(), col, val))
              }}
              close={close}
            />
          )}
          {modal === 'sql' && (
            <SqlDialog
              doc={doc}
              onFilter={(column, value) => {
                close()
                apply(restrictToValue(doc.query, column, value))
              }}
              onOpenResult={(path) => void open(path)}
              close={close}
            />
          )}
          {modal === 'name' && (
            <NameDialog
              close={close}
              apply={(name) =>
                setViews([...doc.views, { name, query: doc.query, sort: doc.sort, sorts: getSorts(doc) }])
              }
            />
          )}
          {modal === 'rename' && menuView && (
            <NameDialog
              close={close}
              title="Renombrar vista"
              initial={menuView.name}
              apply={(name) => setViews(doc.views.map((v, i) => (i === viewIndex ? { ...v, name } : v)))}
            />
          )}
          {modal === 'save' && (
            <SaveDialog
              count={n(status.count)}
              total={n(status.total)}
              hasView={hasView}
              hiddenCount={doc.hidden.length}
              totalColumns={info.columns.length}
              defaultFormat={
                info.format.kind === 'json_root'
                  ? 'json'
                  : info.format.kind === 'json' || info.format.kind === 'jsonl'
                    ? info.format.kind
                    : info.format.separator === '\t'
                      ? 'tsv'
                      : 'csv'
              }
              close={close}
              apply={save}
            />
          )}
          {columnStats && info.columns[columnStats.column] && (
            <StatsDialog
              column={info.columns[columnStats.column]}
              stats={columnStats}
              close={() => setColumnStats(null)}
              filterValue={(value) => apply(restrictToValue(doc.query, columnStats.column, value))}
            />
          )}
          {modal === 'format' && (
            <ImportDialog
              path={info.path}
              format={info.format}
              close={close}
              apply={(format) => confirmClose(doc, () => open(info.path, format, doc.id))}
            />
          )}
          {modal === 'goto' && (
            <Dialog title="Ir a una fila" icon={<LocateFixed />} close={close}>
              <form
                onSubmit={(e) => {
                  e.preventDefault()
                  close()
                  grid.current?.go(Number(jump) - 1, { focus: true })
                }}
              >
                <div className="modalcontent formstack">
                  <label>
                    Posición en la vista actual (1 – {n(status.count)})
                    <input
                      data-initial
                      required
                      type="number"
                      min={1}
                      max={status.count}
                      value={jump}
                      onChange={(e) => setJump(e.target.value)}
                    />
                  </label>
                </div>
                <footer>
                  <button type="button" className="btn" onClick={close}>
                    Cancelar
                  </button>
                  <button className="btn primary">Ir a la fila</button>
                </footer>
              </form>
            </Dialog>
          )}
        </>
      )}
      {modal === 'settings' && <Preferences close={close} prefs={prefs} set={changePreferences} />}
      {modal === 'shortcuts' && <Shortcuts close={close} />}
      {recovery.length > 0 && !restoring && (
        <Dialog title="¿Recuperar la sesión anterior?" icon={<Clock />} close={() => { if (!discarding) setRecovery([]) }}>
          <div className="modalcontent">
            {recoveryError && <p role="alert">{recoveryError}</p>}
            Folio se cerró sin terminar. Se recuperarán las ediciones guardadas localmente si el original
            sigue intacto. Los filtros y el orden se aplicarán si coinciden las columnas. Descartar la
            sesión elimina las copias temporales.
            <ul style={{ maxHeight: '30vh', overflow: 'auto', overflowWrap: 'anywhere' }}>
              {recovery.map((tab) => (
                <li key={tab.path} title={tab.path}>
                  {tab.path.split(/[\\/]/).at(-1)}
                </li>
              ))}
            </ul>
          </div>
          <footer>
            <button className="btn" disabled={discarding} onClick={() => void discardSession()}>
              Descartar sesión
            </button>
            <button className="btn primary" data-initial disabled={discarding} onClick={() => void restoreSession()}>
              Recuperar sesión
            </button>
          </footer>
        </Dialog>
      )}
      {confirm && (
        <Dialog title={confirm.title} icon={<AlertTriangle />} close={() => ask(null)}>
          <div className="modalcontent">{confirm.body}</div>
          <footer>
            <button className="btn" data-initial onClick={() => ask(null)}>
              Cancelar
            </button>
            <button
              className="btn danger"
              onClick={() => {
                ask(null)
                confirm.accept()
              }}
            >
              {confirm.action}
            </button>
          </footer>
        </Dialog>
      )}
    </div>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
