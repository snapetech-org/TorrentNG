import { useEffect, useSyncExternalStore } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { api } from '../api/client'
import { useInterfaceLanguage } from '../lib/interfaceLocale'
import { expireReceipts, receipts, forgetReceipt, observeReceipts, unsettled } from '../lib/storageReceipts'

export function StorageFollowup({active}: {active: boolean}) {
  const { t } = useInterfaceLanguage()
  const qc = useQueryClient()
  const rows = useSyncExternalStore(observeReceipts, receipts)
  const pending = rows.filter(unsettled).length
  const firstExpiry = rows.reduce((min, r) => Math.min(min, r.at + 86400000), Infinity)
  useEffect(() => {
    if (!Number.isFinite(firstExpiry)) return
    const timer = window.setTimeout(expireReceipts, Math.max(0, firstExpiry - Date.now()) + 1)
    return () => window.clearTimeout(timer)
  }, [firstExpiry])
  const following = pending > 0
  useEffect(() => {
    if (!active || !following) return
    let stopped = false
    let timer: number
    let offset = 0
    async function tick() {
      const waiting = receipts().filter(unsettled)
      if (!waiting.length || stopped) return
      // Rotate through the queue, including when one job is unavailable.
      const batch = Array.from({length: Math.min(4, waiting.length)}, (_, i) => waiting[(offset + i) % waiting.length])
      offset += batch.length
      await Promise.allSettled(batch.map(row => api.checkStorageJob(row.id)))
      if (!stopped) {
        if (receipts().some(row => !unsettled(row) && batch.some(b => b.id === row.id))) {
          void qc.invalidateQueries({queryKey: ['torrents']})
          void qc.invalidateQueries({queryKey: ['storage']})
        }
        timer = window.setTimeout(tick, 5000)
      }
    }
    timer = window.setTimeout(tick, 2500)
    return () => { stopped = true; window.clearTimeout(timer) }
  }, [active, following, qc])
  if (!rows.length) return null
  const completed = rows.filter(r => r.state === 'completed').length
  return <details className="tng-job-followup">
    <summary><span role="status">{t('Storage jobs')} · {t('{count} pending', {count: pending})} · {t('{count} completed', {count: completed})} · {t('{count} failed or cancelled', {count: rows.length - pending - completed})}</span></summary>
    <div>
      {rows.map(row => <div key={row.id}>
        <code>{row.id}</code>
        <span>{t(row.action === 'move' ? 'Move' : row.action === 'import' ? 'Import' : 'Delete')} · {t(row.state === 'unknown' ? 'Status unavailable. Check the server before retrying.' :
          row.state === 'pending' ? 'Pending' : row.state === 'completed' ? 'Completed' : row.state === 'cancelled' ? 'Cancelled' : 'Failed. Check the files before retrying.')}</span>
        {unsettled(row) && <button type="button" onClick={() => void api.checkStorageJob(row.id).catch(() => {})}>{t('Check again')}</button>}
        <button type="button" onClick={() => forgetReceipt(row.id)}>{t(unsettled(row) ? 'Stop following' : 'Dismiss')}</button>
      </div>)}
      <small>{t('Stopping follow-up leaves the server job running. This tab keeps receipts for up to one day.')}</small>
    </div>
  </details>
}
