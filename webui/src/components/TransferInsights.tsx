import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { api } from '../api/client'
import type { RemovalImpact } from '../api/client'
import { LocalizedText } from '../lib/LocalizedText'
import { formatRegionalNumber, getRegionalLocale } from '../lib/localeFormat'

export function useRemovalImpact(hash?: string) {
  return useQuery({
    queryKey: ['removal-impact', hash],
    queryFn: () => api.torrents.removalImpact(hash!),
    enabled: Boolean(hash), retry: false, gcTime: 0,
  })
}

export function SharedFiles({ impact }: {impact?: RemovalImpact}) {
  if (!impact) return null
  if (!impact.shared_files) return impact.estimated_reclaim_bytes == null ? null : (
    <div role="status" style={{ color: 'var(--muted)', fontSize: 12, padding: 8 }}>
      <LocalizedText source="Estimated space recovered · {bytes} bytes. Excludes {links} hardlinked and {unknown} unmeasured files. Snapshots and shared blocks may reduce savings."
        parameters={{ bytes: formatRegionalNumber(impact.estimated_reclaim_bytes), links: formatRegionalNumber(impact.linked_files ?? 0), unknown: formatRegionalNumber(impact.unmeasured_files ?? 0) }} />
    </div>
  )
  return <div role="status" style={{ color: 'var(--warning)', fontSize: 12, padding: 8, overflowWrap: 'anywhere' }}>
    <LocalizedText source="{files} shared files · {bytes} bytes protected. Keep the files to preserve the other torrents."
      parameters={{ files: formatRegionalNumber(impact.shared_files), bytes: formatRegionalNumber(impact.shared_bytes) }} />
    <details><summary><LocalizedText source="Other torrents using these files" /></summary>
      {impact.other_torrents.map(hash => <div key={hash}><code>{hash}</code></div>)}
      {impact.owners_truncated && <LocalizedText source="More torrents use these files." />}
    </details>
  </div>
}

export function TransferInsights({hash}: {hash: string}) {
  const [open, setOpen] = useState(false)
  const diagnostics = useQuery({
    queryKey: ['diagnose', hash], queryFn: () => api.torrents.diagnose(hash),
    enabled: open, refetchInterval: open ? 15000 : false, retry: false,
  })
  const events = useQuery({
    queryKey: ['transfer-history', hash], queryFn: () => api.torrents.timeline(hash),
    enabled: open, refetchInterval: open ? 15000 : false, retry: false,
  })
  return <details style={{ fontSize: 12, lineHeight: 1.55, marginBottom: 12, color: 'var(--muted)', overflowWrap: 'anywhere' }}
    onToggle={e => setOpen(e.currentTarget.open)}>
    <summary style={{ cursor: 'pointer', color: 'var(--accent-text)', fontWeight: 650 }}>
      <LocalizedText source="Transfer status and recent changes" />
    </summary>
    {diagnostics.isLoading && <LocalizedText source="Checking transfer…" />}
    {diagnostics.isError && <LocalizedText source="Diagnostics unavailable." />}
    {diagnostics.data?.reasons?.map((reason, i) => <div key={i}>{reason}</div>)}
    {diagnostics.data?.next_actions?.map((action, i) => <div style={{ color: 'var(--text)' }} key={i}>{action}</div>)}
    {Array.isArray(events.data) && events.data.length > 0 && <ol style={{ padding: 0, listStyle: 'none' }}>
      {events.data.map(event => <li key={event.id} style={{ borderTop: '1px solid var(--border)', padding: '4px 0' }}>
        <time style={{ display: 'block', fontSize: 11 }}>{new Date(event.timestamp * 1000).toLocaleString(getRegionalLocale())}</time>
        {event.kind.replaceAll('_', ' ')}
        {event.kind === 'torrent_state_changed' && event.payload?.from && event.payload?.to &&
          <div>{event.payload.from} → {event.payload.to}</div>}
      </li>)}
    </ol>}
  </details>
}
