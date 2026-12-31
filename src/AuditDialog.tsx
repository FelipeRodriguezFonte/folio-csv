import { Fragment, useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { AlertTriangle, Plus, ShieldCheck, Trash2 } from 'lucide-react'
import { Dialog } from './controls'
import {
  type AuditReport,
  type StructureReport,
  type Doc,
  type Status,
  type ValidationReport,
  type ValidationRule,
  type ValidationRuleKind,
  n,
  persist,
  persisted,
  request,
} from './model'

const quoteLabels = {
  unclosed: 'comillas sin cerrar',
  unexpected: 'comillas dentro de un campo sin entrecomillar',
  afterClosing: 'texto después de las comillas de cierre',
}

function OriginalStructure({ data }: { data: StructureReport }) {
  if (!data.affectedRecords) {
    return <p className="hint">Estructura del original · {n(data.records)} registros sin anomalías de campos ni comillas.</p>
  }
  return (
    <details className="structureissues">
      <summary>
        Estructura del original · {n(data.affectedRecords)} {data.affectedRecords === 1 ? 'registro afectado' : 'registros afectados'}
      </summary>
      <p>
        Se esperaban {n(data.expectedFields)} campos por registro. Con menos campos: {n(data.shortRows)}.
        Con más campos: {n(data.longRows)}. Con comillas incorrectas: {n(data.malformedQuotes)}.
      </p>
      <ul>
        {data.samples.map((issue) => (
          <li key={issue.line}>
            Línea {n(issue.line)}{issue.header ? ' (cabecera)' : ''} · {n(issue.fields)} {issue.fields === 1 ? 'campo' : 'campos'}
            {issue.quote && ' · ' + quoteLabels[issue.quote]}
          </li>
        ))}
      </ul>
      <p className="hint">Se muestran las primeras {data.samples.length} incidencias por línea de inicio, antes de las ediciones. Se cuentan aparte de la salud de las columnas.</p>
    </details>
  )
}

type Tab = 'profile' | 'rules'
type SavedProfile = { name: string; rules: ValidationRule[] }

const typeLabels: Record<string, string> = {
  empty: 'Vacía',
  text: 'Texto',
  integer: 'Entero',
  number: 'Número',
  date: 'Fecha',
  boolean: 'Booleano',
  email: 'Email',
  url: 'URL',
  uuid: 'UUID',
  mixed: 'Mixto',
}

const anomalyLabels: Record<string, string> = {
  whitespace: 'Espacio extremo',
  control_char: 'Control/invisible',
  mixed_type: 'Tipo mixto',
  outlier: 'Atípico',
}

const ruleLabels: Record<ValidationRuleKind, string> = {
  not_empty: 'No vacío',
  unique: 'Valor único',
  type: 'Tipo de dato',
  range: 'Rango',
  length: 'Longitud',
  regex: 'Expresión regular',
  allowed_values: 'Valores permitidos',
}

const defaultRule = (column = 0): ValidationRule => ({
  column,
  kind: 'not_empty',
  param: '',
  param2: '',
  caseSensitive: false,
})

function healthClass(score: number): string {
  if (score >= 85) return 'good'
  if (score >= 60) return 'warn'
  return 'bad'
}

export function AuditDialog({
  doc,
  hasView,
  onJump,
  onFilterEmpty,
  close,
}: {
  doc: Doc
  hasView: boolean
  onJump: (docId: number, rowZeroBased: number, inActiveView?: boolean) => void
  onFilterEmpty: (column: number, inActiveView: boolean) => void
  close: () => void
}) {
  const [tab, setTab] = useState<Tab>('profile')
  const [filtered, setFiltered] = useState(false)
  const [report, setReport] = useState<AuditReport | null>(null)
  const [expandedCol, setExpandedCol] = useState<number | null>(null)

  const schemaKey = 'validacion:' + JSON.stringify(doc.info.columns.map((c) => c.name))
  const [profiles, setProfiles] = useState<SavedProfile[]>(() =>
    persisted<SavedProfile[]>(schemaKey, []),
  )
  const [profileName, setProfileName] = useState('')
  const [profileMsg, setProfileMsg] = useState('')
  const [rules, setRules] = useState<ValidationRule[]>(() => [defaultRule(0)])
  const [validation, setValidation] = useState<ValidationReport | null>(null)

  const [busy, setBusy] = useState<'audit' | 'validate' | 'export' | null>(null)
  const [work, setWork] = useState(0)
  const [canceling, setCanceling] = useState(false)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState('')

  useEffect(() => {
    if (!busy) return
    let stale = false
    let timer: number
    async function poll() {
      try {
        const status = await request<Status>('status', { id: doc.id })
        if (!stale) setWork(status.work)
      } catch {
        // Active operation reports errors.
      }
      if (!stale) timer = window.setTimeout(poll, 450)
    }
    timer = window.setTimeout(poll, 450)
    return () => {
      stale = true
      window.clearTimeout(timer)
    }
  }, [busy, doc.id])

  async function runAudit() {
    if (busy) return
    setError('')
    setSaved('')
    setReport(null)
    setExpandedCol(null)
    setBusy('audit')
    setWork(0)
    try {
      const res = await request<AuditReport>('audit', {
        id: doc.id,
        options: { filtered: hasView && filtered },
      })
      setReport(res)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function runValidate() {
    if (busy) return
    setError('')
    setSaved('')
    setValidation(null)
    setBusy('validate')
    setWork(0)
    try {
      const res = await request<ValidationReport>('validate_data', {
        id: doc.id,
        options: { filtered: hasView && filtered, rules },
      })
      setValidation(res)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function exportAuditReport(format: 'csv' | 'json' | 'structure-csv') {
    if (busy) return
    setError('')
    setSaved('')
    setBusy('export')
    try {
      const res = await invoke<{ path: string; count: number } | null>('export_audit', {
        id: doc.id,
        options: { filtered: hasView && filtered },
        format,
      })
      if (res) setSaved(format === 'structure-csv'
        ? `Registros afectados exportados a ${res.path} · ${n(res.count)}`
        : `Informe de calidad guardado en ${res.path} (${n(res.count)} columnas).`)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  async function exportValidationReport(format: 'csv' | 'json') {
    if (busy) return
    setError('')
    setSaved('')
    setBusy('export')
    try {
      const res = await invoke<{ path: string; count: number } | null>('export_validation', {
        id: doc.id,
        options: { filtered: hasView && filtered, rules },
        format,
      })
      if (res) setSaved(`Exportadas ${n(res.count)} incidencias a ${res.path}.`)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(null)
      setCanceling(false)
    }
  }

  function saveProfile(remove = false) {
    const label = profileName.trim()
    if (!label) return
    const next = profiles.filter((p) => p.name !== label)
    if (!remove) next.push({ name: label, rules })
    persist(schemaKey, next)
    setProfiles(next)
    setProfileMsg(remove ? 'Perfil eliminado.' : 'Perfil guardado en este equipo.')
    if (remove) setProfileName('')
  }

  function updateRule(idx: number, patch: Partial<ValidationRule>) {
    setRules((prev) => prev.map((r, i) => (i === idx ? { ...r, ...patch } : r)))
    setValidation(null)
    setSaved('')
    setError('')
  }

  function cancelOrClose() {
    if (!busy) {
      close()
      return
    }
    if (canceling) return
    setCanceling(true)
    void request('cancel', { id: doc.id }).catch((e) => {
      setError(String(e))
      setCanceling(false)
    })
  }

  return (
    <Dialog
      wide
      title={'Auditoría y calidad — «' + doc.info.name + '»'}
      icon={<ShieldCheck />}
      close={cancelOrClose}
    >
      <div className="modalcontent formstack diffbody">
        <div className="audittabs" role="tablist" aria-label="Secciones de auditoría">
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'profile'}
            className={'btn' + (tab === 'profile' ? ' on' : '')}
            disabled={!!busy}
            onClick={() => {
              setTab('profile')
              setError('')
              setSaved('')
            }}
          >
            Perfil de calidad
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'rules'}
            className={'btn' + (tab === 'rules' ? ' on' : '')}
            disabled={!!busy}
            onClick={() => {
              setTab('rules')
              setError('')
              setSaved('')
            }}
          >
            Reglas de validación
          </button>
        </div>

        {hasView && (
          <label className="check">
            <input
              type="checkbox"
              checked={filtered}
              disabled={!!busy}
              onChange={(e) => {
                setFiltered(e.target.checked)
                setReport(null)
                setValidation(null)
              }}
            />
            Solo vista actual ({n(doc.info.status.count)} filas)
          </label>
        )}

        {tab === 'profile' ? (
          <>
            <div className="replacechecks diffactions">
              <button type="button" className="btn primary" disabled={!!busy} onClick={() => void runAudit()}>
                {busy === 'audit' ? 'Analizando…' : 'Analizar calidad'}
              </button>
              {report && (
                <>
                  <button
                    type="button"
                    className="btn"
                    disabled={!!busy}
                    onClick={() => void exportAuditReport('csv')}
                  >
                    Exportar CSV
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={!!busy}
                    onClick={() => void exportAuditReport('json')}
                  >
                    Exportar JSON
                  </button>
                  {!!report.structure?.affectedRecords && !(hasView && filtered) && (
                    <button type="button" className="btn" disabled={!!busy}
                      onClick={() => void exportAuditReport('structure-csv')}>
                      Exportar incidencias de estructura (CSV)
                    </button>
                  )}
                </>
              )}
            </div>

            {busy && (
              <div className="diffprogress" role="status">
                <progress aria-label="Progreso" />
                {canceling ? 'Cancelando…' : busy === 'export' ? 'Exportando…' : 'Analizando calidad…'}
                {work > 0 && ' ' + n(work) + ' filas'}
              </div>
            )}
            {error && (
              <div role="alert" className="validation">
                {error}
              </div>
            )}
            {saved && (
              <div role="status" className="replacepreview">
                {saved}
              </div>
            )}

            {report && (
              <>
                <div className="statsgrid">
                  <div className={'statcard healthcard ' + healthClass(report.healthScore)}>
                    <span>Salud</span>
                    <b>{report.healthScore} / 100</b>
                  </div>
                  <div className="statcard">
                    <span>Filas analizadas</span>
                    <b>{n(report.totalRows)}</b>
                  </div>
                  <div className="statcard">
                    <span>Incidencias de columna</span>
                    <b>{n(report.totalIssues)}</b>
                  </div>
                  <div className="statcard">
                    <span>Filas vacías</span>
                    <b>{n(report.emptyRows)}</b>
                  </div>
                </div>
                {report.structure && <OriginalStructure data={report.structure} />}
                <div className="grouptablewrap">
                  <table className="grouptable audittable">
                    <thead>
                      <tr>
                        <th>Columna</th>
                        <th>Tipo</th>
                        <th style={{ textAlign: 'right' }}>Vacíos</th>
                        <th style={{ textAlign: 'right' }}>Únicos</th>
                        <th>Incidencias</th>
                        <th>Acciones</th>
                      </tr>
                    </thead>
                    <tbody>
                      {report.columns.map((col) => {
                        const issues: string[] = []
                        if (col.whitespaceIssues > 0) issues.push(`${n(col.whitespaceIssues)} espacios`)
                        if (col.controlCharIssues > 0) issues.push(`${n(col.controlCharIssues)} control`)
                        if (col.mixedTypeIssues > 0) issues.push(`${n(col.mixedTypeIssues)} tipo mixto`)
                        if (col.inconsistentCaseGroups > 0)
                          issues.push(`${n(col.inconsistentCaseGroups)} mayús. mixtas`)
                        if (col.outlierCount > 0) issues.push(`${n(col.outlierCount)} atípicos`)
                        const isOpen = expandedCol === col.column
                        return (
                          <Fragment key={col.column}>
                            <tr>
                              <td>
                                <strong>{col.name}</strong>
                              </td>
                              <td>
                                {typeLabels[col.inferredType] ?? col.inferredType}
                                {col.isUniqueKey && <span className="pkbadge">PK</span>}
                              </td>
                              <td style={{ textAlign: 'right' }}>
                                {n(col.empty)} ({col.emptyPct.toFixed(1)}%)
                              </td>
                              <td style={{ textAlign: 'right' }}>
                                {n(col.unique)}
                                {col.uniqueCapped ? '+' : ''}
                              </td>
                              <td>{issues.length ? issues.join(' · ') : 'OK'}</td>
                              <td className="auditactions">
                                {col.sampleIssueRows.length > 0 && (
                                  <button
                                    type="button"
                                    className="link"
                                    aria-expanded={isOpen}
                                    onClick={() => setExpandedCol(isOpen ? null : col.column)}
                                  >
                                    {isOpen ? 'Ocultar' : 'Ejemplos'}
                                  </button>
                                )}
                                {col.empty > 0 && (
                                  <button
                                    type="button"
                                    className="link"
                                    disabled={!!busy}
                                    onClick={() => onFilterEmpty(col.column, report.filtered)}
                                  >
                                    Filtrar vacíos
                                  </button>
                                )}
                              </td>
                            </tr>
                            {isOpen && (
                              <tr className="auditsamples">
                                <td colSpan={6}>
                                  {col.sampleIssueRows.map((s, si) => (
                                    <div className="auditsamplerow" key={si}>
                                      <button
                                        type="button"
                                        className="link rowjump"
                                        onClick={() =>
                                          onJump(
                                            doc.id,
                                            (report.filtered ? s.row : s.logicalRow) - 1,
                                            report.filtered,
                                          )
                                        }
                                      >
                                        Fila {n(report.filtered ? s.row : s.logicalRow)}
                                      </button>
                                      <span className="hint">{anomalyLabels[s.kind] ?? s.kind}</span>
                                      <code>{s.value}</code>
                                    </div>
                                  ))}
                                </td>
                              </tr>
                            )}
                          </Fragment>
                        )
                      })}
                    </tbody>
                  </table>
                </div>
              </>
            )}
          </>
        ) : (
          <>
            <div className="profiletools">
              <select
                aria-label="Perfiles de validación"
                value=""
                disabled={!!busy}
                onChange={(e) => {
                  const found = profiles[Number(e.target.value)]
                  if (found) {
                    setProfileName(found.name)
                    setRules(found.rules)
                    setValidation(null)
                    setProfileMsg('Perfil cargado.')
                  }
                }}
              >
                <option value="" disabled>
                  {profiles.length ? 'Cargar perfil…' : 'Sin perfiles'}
                </option>
                {profiles.map((p, i) => (
                  <option key={p.name} value={i}>
                    {p.name}
                  </option>
                ))}
              </select>
              <input
                aria-label="Nombre del perfil"
                placeholder="Nombre del perfil"
                value={profileName}
                disabled={!!busy}
                onChange={(e) => setProfileName(e.target.value)}
              />
              <button
                type="button"
                className="btn"
                disabled={!!busy || !profileName.trim()}
                onClick={() => saveProfile(false)}
              >
                {profiles.some((p) => p.name === profileName.trim()) ? 'Actualizar' : 'Guardar perfil'}
              </button>
              {profiles.some((p) => p.name === profileName.trim()) && (
                <button
                  type="button"
                  className="btn"
                  disabled={!!busy}
                  onClick={() => saveProfile(true)}
                >
                  Eliminar
                </button>
              )}
            </div>
            {profileMsg && (
              <div role="status" className="hint">
                {profileMsg}
              </div>
            )}

            <div className="ruleeditor">
              {rules.map((r, idx) => (
                <div className="rulerow" key={idx}>
                  <select
                    aria-label={'Columna regla ' + (idx + 1)}
                    disabled={!!busy}
                    value={r.column}
                    onChange={(e) => updateRule(idx, { column: Number(e.target.value) })}
                  >
                    {doc.info.columns.map((c, ci) => (
                      <option key={ci} value={ci}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                  <select
                    aria-label={'Regla ' + (idx + 1)}
                    disabled={!!busy}
                    value={r.kind}
                    onChange={(e) =>
                      updateRule(idx, {
                        kind: e.target.value as ValidationRuleKind,
                        param: e.target.value === 'type' ? 'email' : '',
                        param2: '',
                      })
                    }
                  >
                    {(Object.keys(ruleLabels) as ValidationRuleKind[]).map((k) => (
                      <option key={k} value={k}>
                        {ruleLabels[k]}
                      </option>
                    ))}
                  </select>
                  {r.kind === 'type' && (
                    <select
                      aria-label={'Tipo regla ' + (idx + 1)}
                      disabled={!!busy}
                      value={r.param || 'email'}
                      onChange={(e) => updateRule(idx, { param: e.target.value })}
                    >
                      <option value="integer">Entero</option>
                      <option value="number">Número</option>
                      <option value="date">Fecha</option>
                      <option value="boolean">Booleano</option>
                      <option value="email">Email</option>
                      <option value="url">URL</option>
                      <option value="uuid">UUID</option>
                    </select>
                  )}
                  {(r.kind === 'range' || r.kind === 'length') && (
                    <>
                      <input
                        aria-label={'Mínimo regla ' + (idx + 1)}
                        placeholder="Mín."
                        disabled={!!busy}
                        value={r.param}
                        onChange={(e) => updateRule(idx, { param: e.target.value })}
                      />
                      <input
                        aria-label={'Máximo regla ' + (idx + 1)}
                        placeholder="Máx."
                        disabled={!!busy}
                        value={r.param2}
                        onChange={(e) => updateRule(idx, { param2: e.target.value })}
                      />
                    </>
                  )}
                  {r.kind === 'regex' && (
                    <input
                      aria-label={'Patrón regla ' + (idx + 1)}
                      placeholder="Expresión regular"
                      disabled={!!busy}
                      value={r.param}
                      onChange={(e) => updateRule(idx, { param: e.target.value })}
                    />
                  )}
                  {r.kind === 'allowed_values' && (
                    <input
                      aria-label={'Valores regla ' + (idx + 1)}
                      placeholder="a|b|c"
                      disabled={!!busy}
                      value={r.param}
                      onChange={(e) => updateRule(idx, { param: e.target.value })}
                    />
                  )}
                  {(r.kind === 'unique' || r.kind === 'allowed_values' || r.kind === 'regex') && (
                    <label className="check" title="Distinguir mayúsculas">
                      <input
                        type="checkbox"
                        checked={r.caseSensitive}
                        disabled={!!busy}
                        onChange={(e) => updateRule(idx, { caseSensitive: e.target.checked })}
                      />
                      Aa
                    </label>
                  )}
                  <button
                    type="button"
                    className="icon"
                    aria-label={'Quitar regla ' + (idx + 1)}
                    disabled={!!busy || rules.length <= 1}
                    onClick={() => {
                      setRules(rules.filter((_, i) => i !== idx))
                      setValidation(null)
                    }}
                  >
                    <Trash2 />
                  </button>
                </div>
              ))}
              <button
                type="button"
                className="link"
                disabled={!!busy}
                onClick={() => {
                  setRules([...rules, defaultRule(0)])
                  setValidation(null)
                }}
              >
                <Plus />
                Añadir regla
              </button>
            </div>

            <div className="replacechecks diffactions">
              <button
                type="button"
                className="btn primary"
                disabled={!!busy}
                onClick={() => void runValidate()}
              >
                {busy === 'validate' ? 'Validando…' : 'Validar datos'}
              </button>
              {validation && validation.totalViolations > 0 && (
                <>
                  <button
                    type="button"
                    className="btn"
                    disabled={!!busy}
                    onClick={() => void exportValidationReport('csv')}
                  >
                    Exportar incidencias CSV
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={!!busy}
                    onClick={() => void exportValidationReport('json')}
                  >
                    Exportar incidencias JSON
                  </button>
                </>
              )}
            </div>

            {busy && (
              <div className="diffprogress" role="status">
                <progress aria-label="Progreso" />
                {canceling ? 'Cancelando…' : busy === 'export' ? 'Exportando…' : 'Validando…'}
                {work > 0 && ' ' + n(work) + ' filas'}
              </div>
            )}
            {error && (
              <div role="alert" className="validation">
                {error}
              </div>
            )}
            {saved && (
              <div role="status" className="replacepreview">
                {saved}
              </div>
            )}

            {validation && (
              <>
                <div className="statsgrid">
                  <div className="statcard">
                    <span>Válidas</span>
                    <b>{n(validation.validRows)}</b>
                  </div>
                  <div className="statcard">
                    <span>Con error</span>
                    <b>{n(validation.invalidRows)}</b>
                  </div>
                  <div className="statcard">
                    <span>Incidencias</span>
                    <b>{n(validation.totalViolations)}</b>
                  </div>
                  <div className="statcard">
                    <span>Calidad</span>
                    <b>
                      {validation.totalRows === 0
                        ? '100'
                        : ((validation.validRows / validation.totalRows) * 100).toFixed(1)}
                      %
                    </b>
                  </div>
                </div>
                {validation.perRule.some((r) => r.uniqueCapped) && (
                  <div className="readwarning" role="status">
                    <AlertTriangle />
                    Una regla de unicidad superó las 500.000 claves distintas y dejó de comprobar
                    duplicados posteriores.
                  </div>
                )}
                {validation.samplesCapped && (
                  <div className="readwarning" role="status">
                    <AlertTriangle />
                    Se muestran las primeras 500 incidencias. Usa «Exportar incidencias» para obtener
                    el listado completo.
                  </div>
                )}
                {validation.samples.length > 0 && (
                  <div className="grouptablewrap">
                    <table className="grouptable">
                      <thead>
                        <tr>
                          <th>Fila</th>
                          <th>Columna</th>
                          <th>Regla</th>
                          <th>Valor</th>
                        </tr>
                      </thead>
                      <tbody>
                        {validation.samples.map((s, i) => (
                          <tr key={i}>
                            <td>
                              <button
                                type="button"
                                className="link rowjump"
                                onClick={() =>
                                  onJump(
                                    doc.id,
                                    (validation.filtered ? s.row : s.logicalRow) - 1,
                                    validation.filtered,
                                  )
                                }
                              >
                                Fila {n(validation.filtered ? s.row : s.logicalRow)}
                              </button>
                            </td>
                            <td>{s.columnName}</td>
                            <td>{s.ruleLabel}</td>
                            <td>{s.value || '∅'}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </>
            )}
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
