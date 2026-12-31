import { getSorts, keyFor, persisted, type Doc, type Format } from './model'

export type SessionTab = Pick<Doc, 'query' | 'sorts' | 'order' | 'hidden' | 'widths' | 'frozen'> & {
  recoveryToken?: string
  path: string
  format: Format
  schema: string
  active: boolean
}

export function readSession(): SessionTab[] {
  const tabs = persisted<SessionTab[]>('session-v1', [])
  if (!Array.isArray(tabs)) return []
  return tabs.filter(
    (t) =>
      t &&
      typeof t.path === 'string' &&
      t.path &&
      t.format &&
      typeof t.schema === 'string' &&
      typeof t.query?.search === 'string' &&
      Array.isArray(t.query.groups) &&
      Array.isArray(t.sorts) &&
      Array.isArray(t.order) &&
      Array.isArray(t.hidden) &&
      Number.isInteger(t.frozen) &&
      t.widths &&
      typeof t.widths === 'object',
  )
}

export function sessionTabs(docs: Doc[], active?: number): SessionTab[] {
  return docs.flatMap((d) => {
    const { path, format } = d.info
    if (!path || d.info.status.error) return []
    return [
      {
        recoveryToken: d.recoveryToken,
        path,
        format,
        active: d.id === active,
        schema: keyFor(d.info),
        query: d.query,
        sorts: getSorts(d),
        order: d.order,
        hidden: d.hidden,
        widths: d.widths,
        frozen: d.frozen,
      },
    ]
  })
}
