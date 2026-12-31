import { useState } from 'react'
import { api } from '../api/client'
import { useInterfaceLanguage } from '../lib/interfaceLocale'
import { formatRegionalNumber as count } from '../lib/localeFormat'

const labels = {
  existing: 'Protected destination',
  conflicting_identity: 'Identity conflict',
  conflicting_tracker: 'Tracker differences',
  conflicting_location: 'Path conflict',
  multiple_active: 'Multiple active owners',
  incomplete: 'Incomplete',
  unknown_state: 'Unknown state',
  missing_files: 'Check files and mapping',
  unmatched: 'Live inventory mismatch',
  review: 'Needs verification',
  overlap: 'Overlapping registrations',
} as const
type Decision = keyof typeof labels
const checks = { verified: 'Last hash check passed', held: 'Verification hold' } as const
type Row = {
  check?: keyof typeof checks
  checked?: number
  identity: { v1: string | null; v2: string | null }
  sources: string[]
  decision: Decision
  session_decision?: Decision
  shares_files: boolean
  bytes: number
}
type Report = {
  skipped: number
  target_count: number
  items: Row[]
  live?: { qb: number; rt: number; at: number; unmatched_qb: number; unmatched_rt: number }
}

function validCount(n: unknown): n is number {
  return typeof n === 'number' && Number.isSafeInteger(n) && n >= 0
}

export function parseReport(input: unknown): Report {
  const r = input as Report
  if (!r || !validCount(r.skipped) || !validCount(r.target_count) ||
      !Array.isArray(r.items) || r.items.length > 100000 ||
      (r.live !== undefined && (!r.live || ![r.live.qb, r.live.rt, r.live.at, r.live.unmatched_qb,
        r.live.unmatched_rt].every(validCount) || r.live.at > 8640000000000))) throw Error()
  for (const row of r.items) {
    const { v1, v2 } = row.identity
    if ((!v1 && !v2) || (v1 !== null && (typeof v1 !== 'string' || !/^[a-f0-9]{40}$/.test(v1))) ||
        (v2 !== null && (typeof v2 !== 'string' || !/^[a-f0-9]{64}$/.test(v2))) ||
        (row.check !== undefined && (!Object.hasOwn(checks, row.check) || !validCount(row.checked) || row.checked > 8640000000000)) ||
        !Object.hasOwn(labels, row.decision) ||
        (row.session_decision !== undefined && !Object.hasOwn(labels, row.session_decision)) ||
        !validCount(row.bytes) || typeof row.shares_files !== 'boolean' ||
        !Array.isArray(row.sources) || !row.sources.length ||
        !row.sources.every(s => s === 'QBittorrent' || s === 'RTorrent')) throw Error()
  }
  return r
}

export default function MigrationPanel() {
  const { t } = useInterfaceLanguage()
  const [report, setReport] = useState<Report>()
  const [state, setState] = useState<'idle' | 'busy' | 'error'>('idle')
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState('')
  const [page, setPage] = useState(0)
  async function load(file?: File) {
    setState('busy')
    setReport(undefined)
    try {
      if (file && file.size > 32 * 1024 * 1024) throw Error()
      setReport(parseReport(file ? JSON.parse(await file.text()) : await api.migrationInventory()))
      setState('idle')
      setPage(0)
      setQuery('')
      setFilter('')
    } catch { setState('error') }
  }
  const rows = report?.items ?? []
  const matches = rows.filter(row =>
    (!filter || row.check === filter || row.decision === filter || row.session_decision === filter) &&
    Object.values(row.identity).some(hash => hash?.includes(query.trim().toLowerCase())))
  const live = report?.live
  const size = 25
  const controls = { display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 10 } as const
  return <section style={{ display: 'grid', gap: 10, minWidth: 0 }}>
    <strong>{t('Migration centre')}</strong>
    <div>{t('Review only. This snapshot cannot start, stop or import torrents.')}</div>
    <div style={controls}>
      <button disabled={state === 'busy'} onClick={() => void load()}>{t('Load server inventory')}</button>
      <label>{t('Open local report')} <input type="file" accept=".json" disabled={state === 'busy'}
        onChange={e => { const file = e.target.files?.[0]; if (file) void load(file); e.target.value = '' }} /></label>
    </div>
    {state === 'error' && <div role="alert">{t('Inventory unavailable or invalid. Choose a tng-seed JSON report.')}</div>}
    {state === 'busy' && <div role="status">{t('Loading inventory…')}</div>}
    {report && <>
      <div style={controls}>
        <b>{count(rows.length)} {t('swarms')}</b>
        <span>{count(report.skipped)} {t('skipped records')}</span>
        <span>{count(report.target_count)} {t('destination metainfo files')}</span>
      </div>
      {live ? <div style={controls}>
        <time>{new Date(live.at * 1000).toLocaleString()}</time>
        <span>qBittorrent {count(live.qb)}</span><span>rTorrent {count(live.rt)}</span>
        <b>{count(live.unmatched_qb + live.unmatched_rt)} {t('live entries without metainfo')}</b>
      </div> : <div>{t('Session files only. Live ownership is unknown.')}</div>}
      <div style={controls}>
        <select aria-label={t('Review reason')} value={filter} onChange={e => { setFilter(e.target.value); setPage(0) }}>
          <option value="">{t('All reasons')}</option>
          {Object.entries(checks).map(([key, title]) => <option value={key} key={key}>{t(title)} ({count(rows.filter(r => r.check === key).length)})</option>)}
          {Object.entries(labels).map(([key, title]) => <option value={key} key={key}>{t(title)} ({count(rows.filter(r => r.decision === key || r.session_decision === key).length)})</option>)}
        </select>
        <input type="search" aria-label={t('Find infohash')} placeholder={t('Find infohash')} value={query}
          onChange={e => { setQuery(e.target.value); setPage(0) }} />
      </div>
      <div style={{ overflowX: 'auto' }}>
        <table style={{ width: '100%', textAlign: 'left', fontSize: 12 }}>
          <thead><tr><th>{t('Infohash')}</th><th>{t('Sources')}</th><th>{t('Review reason')}</th></tr></thead>
          <tbody>{matches.slice(page * size, page * size + size).map((r, i) =>
            <tr key={i}>
              <td style={{ overflowWrap: 'anywhere', maxWidth: '30ch', paddingBlock: 5 }}>
                {Object.values(r.identity).map(h => h && <code key={h} style={{ display: 'block' }}>{h}</code>)}
              </td>
              <td>{r.sources.map(s => s === 'QBittorrent' ? 'qBittorrent' : 'rTorrent').join(' + ')}</td>
              <td>{r.check && r.checked !== undefined && <div>
                <strong>{t(checks[r.check])}</strong> · <time>{new Date(r.checked * 1000).toLocaleString()}</time>
              </div>}
                {t(labels[r.decision])}
                {r.session_decision && r.session_decision !== r.decision && <div>{t(labels[r.session_decision])}</div>}
                {r.shares_files && <div>{t('Shared files')}</div>}
              </td>
            </tr>)}</tbody>
        </table>
      </div>
      <div style={controls}>
        <button disabled={!page} onClick={() => setPage(page - 1)}>{t('Previous')}</button>
        <span role="status">{matches.length ? count(page * size + 1) : 0}–{count(Math.min((page + 1) * size, matches.length))} / {count(matches.length)}</span>
        <button disabled={(page + 1) * size >= matches.length} onClick={() => setPage(page + 1)}>{t('Next')}</button>
      </div>
    </>}
  </section>
}
