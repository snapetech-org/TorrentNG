import { advice, configuredCap, explainEvent } from '../lib/transferAdvice'
import type { TorrentSummary } from '../api/client'
import { destination } from './ChooseFiles'
import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { api } from '../api/client'
import type { RemovalImpact } from '../api/client'
import { LocalizedText } from '../lib/LocalizedText'
import { formatRegionalNumber, getRegionalLocale } from '../lib/localeFormat'

export function useRemovalImpact(selection?: string | string[]) {
  const hashes = typeof selection === 'string' ? [selection] : (selection ?? [])
  return useQuery({
    queryKey: ['removal-impact', hashes],
    queryFn: async () => {
      const result = hashes.length === 1 ? await api.torrents.removalImpact(hashes[0])
        : await api.torrents.bulkRemovalImpact(hashes)
      if (!Number.isSafeInteger(result?.shared_files) || result.shared_files < 0 || !Array.isArray(result.other_torrents)) {
        throw new Error('Missing ownership data')
      }
      return result
    },
    enabled: hashes.length > 0 && hashes.length <= 1024, retry: false, gcTime: 0,
  })
}

export function RemovalWarning({failed, retry, large}: {failed: boolean; retry: () => void; large?: boolean}) {
  if (large) return <div role="alert"><LocalizedText source="Review up to 1,024 torrents at once to delete files. You can still keep the files." /></div>
  if (!failed) return null
  return <div role="alert"><LocalizedText source="Could not check shared files. You can still remove torrents and keep the files." />{' '}
    <button type="button" onClick={retry}><LocalizedText source="Retry" /></button></div>
}

// Keep the original callback and target together for the entire grace
// period. Closing the dialog, changing selection or losing consent cancels it.
export function RemovalActions({keep, disabled, children}: {
  keep: () => void; disabled: boolean; children: React.ReactNode
}) {
  const [queued, setQueued] = useState<{run: () => void} | null>(null)
  useEffect(() => {
    if (!queued || disabled) return
    const timer = window.setTimeout(() => { setQueued(null); queued.run() }, 8000)
    return () => window.clearTimeout(timer)
  }, [queued, disabled])
  if (queued) return <div role="status">
    <LocalizedText source="Removing from the list in 8 seconds. Files will stay on disk." />{' '}
    <button type="button" className="tng-delete-cancel-action" onClick={() => setQueued(null)}><LocalizedText source="Undo" /></button>{' '}
    <button type="button" disabled={disabled} className="tng-delete-action" onClick={() => { setQueued(null); queued.run() }}><LocalizedText source="Remove now" /></button>
  </div>
  return <>
    <button type="button" className="tng-delete-action tng-delete-action-keep-files" onClick={() => setQueued({run: keep})} disabled={disabled}><LocalizedText source="Remove torrent (keep files)" /></button>
    {children}
  </>
}

export function SharedFiles({ impact }: {impact?: RemovalImpact}) {
  if (!impact) return null
  if (!impact.shared_files) return impact.estimated_reclaim_bytes == null ? null : (
    <div role="status" style={{ color: 'var(--muted)', fontSize: 12, padding: 8 }}>
      <LocalizedText source="Logical selection · {bytes} bytes. " parameters={{bytes:formatRegionalNumber(impact.logical_bytes)}} />
      <LocalizedText source="Estimated space recovered · {bytes} bytes. Excludes {links} hardlinked and {unknown} unmeasured files. Snapshots and shared blocks may reduce savings."
        parameters={{ bytes: formatRegionalNumber(impact.estimated_reclaim_bytes), links: formatRegionalNumber(impact.linked_files ?? 0), unknown: formatRegionalNumber(impact.unmeasured_files ?? 0) }} />
    </div>
  )
  return <div role="status" style={{ color: 'var(--warning)', fontSize: 12, padding: 8, overflowWrap: 'anywhere' }}>
    <LocalizedText source="{files} shared files · {bytes} bytes protected. Keep the files to preserve the other torrents."
      parameters={{ files: formatRegionalNumber(impact.shared_files), bytes: formatRegionalNumber(impact.shared_bytes) }} />
    {Boolean(impact.shared_with_selection) && <div><LocalizedText source="Some items in this selection use the same path. Remove extra entries with files kept first." /></div>}
    {impact.other_torrents.length > 0 && <details><summary><LocalizedText source="Other torrents using these files" /></summary>
      {impact.other_torrents.map(hash => <div key={hash}><code>{hash}</code></div>)}
      {impact.owners_truncated && <LocalizedText source="More torrents use these files." />}
    </details>}
  </div>
}

export function TransferInsights({item, trackers}: {item: TorrentSummary; trackers?: number}) {
  const hash = item.hash
  const [open, setOpen] = useState(false)
  const diagnostics = useQuery({
    queryKey: ['diagnose', hash], queryFn: () => api.torrents.diagnose(hash),
    enabled: open, refetchInterval: open ? 15000 : false, retry: false,
  })
  const events = useQuery({
    queryKey: ['transfer-history', hash], queryFn: () => api.torrents.timeline(hash),
    enabled: open, refetchInterval: open ? 15000 : false, retry: false,
  })
  const options = {enabled: open, refetchInterval: open ? 15000 : false as const, retry: false, gcTime: 0}
  const local = useQuery({...options, queryKey: ['diagnose-limit',hash], queryFn: () => api.torrents.limits(hash)})
  const global = useQuery({...options, queryKey: ['diagnose-global'], queryFn: api.transferLimits})
  const storage = useQuery({...options, queryKey: ['storage'], queryFn: api.storage})
  const root = item.directory && !storage.isError ? destination(storage.data?.roots ?? [], item.directory) : undefined
  const evidence = {item, report: diagnostics.isError ? undefined : diagnostics.data, trackers, root,
    local: local.isError ? undefined : local.data, global: global.isError ? undefined : global.data}
  const cap = configuredCap(evidence)
  const checks = [diagnostics, events, storage, local, global]
  return <details style={{ fontSize: 12, lineHeight: 1.55, marginBottom: 12, color: 'var(--muted)', overflowWrap: 'anywhere' }}
    onToggle={e => setOpen(e.currentTarget.open)}>
    <summary style={{ cursor: 'pointer', color: 'var(--accent-text)', fontWeight: 650 }}>
      <LocalizedText source="Transfer status and recent changes" />
    </summary>
    {diagnostics.isLoading && <LocalizedText source="Checking transfer…" />}
    {!diagnostics.isLoading && <div style={{ color: 'var(--text)', marginBlock: 6 }} role="status">
      <LocalizedText source={advice(evidence)} />
    </div>}
    {cap && <p><LocalizedText source={cap.shared ? 'Shared download ceiling · {rate} KiB/s across all torrents' : 'Torrent download ceiling · {rate} KiB/s'}
      parameters={{rate: formatRegionalNumber(cap.bytes / 1024)}} /></p>}
    {(!root && !storage.isLoading) && <div><LocalizedText source="Storage status unknown for this folder." /></div>}
    {(global.isError || local.isError) && <div><LocalizedText source="Some rate limits could not be checked." /></div>}
    {root && evidence.report && root.available_bytes > 0 && evidence.report.bytes_left > root.available_bytes &&
      <div><LocalizedText source="Remaining bytes exceed free space. Files already allocated may reduce the space needed." /></div>}
    {!diagnostics.isError && diagnostics.data?.reasons?.map((reason, i) => <div key={i}>{reason}</div>)}
    <button type="button" className="tng-picker-open" disabled={!open || checks.some(q => q.isFetching)}
      onClick={() => checks.forEach(q => {void q.refetch()})}><LocalizedText source="Check again" /></button>
    {events.isError && <div><LocalizedText source="History unavailable. The cause of past changes is unknown." /></div>}
    {!events.isError && events.data?.length === 0 && <div><LocalizedText source="No recent events were retained for this torrent." /></div>}
    {Array.isArray(events.data) && events.data.length > 0 && <ol style={{ padding: 0, listStyle: 'none' }}>
      {events.data.map(event => <li key={event.id} style={{ borderTop: '1px solid var(--border)', padding: '4px 0' }}>
        <time style={{ display: 'block', fontSize: 11 }}>{new Date(event.timestamp * 1000).toLocaleString(getRegionalLocale())}</time>
        {explainEvent(event) ? <LocalizedText source={explainEvent(event)!} /> : event.kind.replaceAll('_', ' ')}
        {event.kind === 'torrent_state_changed' && event.payload?.from && event.payload?.to &&
          <div>{event.payload.from} → {event.payload.to}</div>}
      </li>)}
    </ol>}
  </details>
}
