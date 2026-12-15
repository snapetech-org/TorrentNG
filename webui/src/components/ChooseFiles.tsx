import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api, type StorageRoot, type TorrentFile } from '../api/client'
import { useInterfaceLanguage } from '../lib/interfaceLocale'
import { formatRegionalNumber } from '../lib/localeFormat'

export function destination(roots: StorageRoot[], path: string) {
  const normal = (s: string) => s.replaceAll('\\', '/').replace(/\/+$/, '')
  if (!path) return roots.length === 1 ? roots[0] : undefined
  const dir = normal(path)
  return roots.filter(r => dir === normal(r.path) || dir.startsWith(normal(r.path) + '/'))
    .sort((a, b) => b.path.length - a.path.length)[0]
}

export function priorityChanges(files: TorrentFile[], skipped: Set<number>) {
  const skip = files.filter(f => skipped.has(f.index) && f.priority !== 0).map(f => f.index)
  const want = files.filter(f => !skipped.has(f.index) && f.priority === 0).map(f => f.index)
  return [{ ids: want, priority: 1 }, { ids: skip, priority: 0 }]
}

const size = (n: number) => n < 1024 * 1024 ? formatRegionalNumber(n) + ' B'
  : formatRegionalNumber(n / (1024 * 1024), { maximumFractionDigits: 1 }) + ' MiB'

interface Props {
  hash: string
  start: boolean
  path: string
  busy: boolean
  setBusy: (busy: boolean) => void
  onClose: () => void
}

export function ChooseFiles({ hash, start, path, busy, setBusy, onClose }: Props) {
  const { t } = useInterfaceLanguage()
  const client = useQueryClient()
  const [filter, setFilter] = useState('')
  const [limit, setLimit] = useState(100)
  const [skipped, setSkipped] = useState(new Set<number>())
  const [error, setError] = useState('')
  const query = useQuery({
    queryKey: ['pick-files', hash], queryFn: () => api.torrents.files(hash), gcTime: 0,
    refetchInterval: q => q.state.data?.length ? false : 1800,
    refetchOnWindowFocus: false, retry: false,
  })
  const { data: storage } = useQuery({ queryKey: ['storage'], queryFn: api.storage, retry: false })
  const files = query.data ?? []
  const matches = files.filter(file => file.path.toLocaleLowerCase().includes(filter.toLocaleLowerCase()))
  const wanted = files.filter(file => !skipped.has(file.index))
  const total = wanted.reduce((sum, f) => sum + f.size_bytes, 0)
  const root = destination(storage?.roots ?? [], path)
  const blocked = root && (root.readonly || !root.ok)
  function toggle(rows: TorrentFile[], skip: boolean) {
    const next = new Set(skipped)
    rows.forEach(f => { if (skip) next.add(f.index); else next.delete(f.index) })
    setSkipped(next)
  }
  async function apply() {
    setBusy(true)
    setError('')
    try {
      // Read back current priorities after partial failures and retries.
      const current = await api.torrents.files(hash)
      if (current.length !== files.length || current.some((f, i) => f.index !== files[i].index || f.path !== files[i].path)) {
        await query.refetch()
        setSkipped(new Set())
        setError(t('The file list changed. Review the selection again.'))
        return
      }
      for (const { ids, priority } of priorityChanges(current, skipped)) {
        for (let i = 0; i < ids.length; i += 1024)
          await api.torrents.setFilePriority(hash, ids.slice(i, i + 1024), priority)
      }
      const saved = await api.torrents.files(hash)
      if (saved.length !== current.length || saved.some(f => (f.priority === 0) !== skipped.has(f.index)))
        throw new Error('priority mismatch')
      if (start) await api.torrents.start(hash)
      onClose()
    } catch {
      setError(t('Could not confirm all changes. Check the torrent before retrying.'))
    } finally {
      void client.invalidateQueries({ queryKey: ['torrents'] })
      setBusy(false)
    }
  }
  return <section className="tng-picker">
    <p>{t('Added paused. Closing this window leaves the torrent in your library.')}</p>
    {!files.length && <p role="status">{t(query.isError ? 'File details unavailable. Retrying…' : 'Waiting for file names from peers. No payload will start automatically.')}</p>}
    {files.length > 0 && <>
      <input autoFocus type="search" placeholder={t('Filter files')} aria-label={t('Filter files')} value={filter}
        onChange={e => { setFilter(e.target.value); setLimit(100) }} />
      <div>
        <button type="button" disabled={busy} onClick={() => toggle(matches, false)}>{t('Select matches')}</button>
        <button type="button" disabled={busy} onClick={() => toggle(matches, true)}>{t('Skip matches')}</button>
      </div>
      <div className="tng-picker-list">
        {matches.slice(0, limit).map(f => <label key={f.index}>
          <input type="checkbox" disabled={busy} checked={!skipped.has(f.index)} onChange={e => toggle([f], !e.target.checked)} />
          <bdi dir="auto">{f.path}</bdi><small>{size(f.size_bytes)}</small>
        </label>)}
        {matches.length > limit && <button type="button" onClick={() => setLimit(limit + 100)}>{t('Show more')}</button>}
      </div>
      <strong aria-live="polite">{t('{count} selected', { count: wanted.length })} · {size(total)}</strong>
      {root && <small>{root.path} · {t('{space} available', { space: size(root.available_bytes) })}</small>}
      {blocked && <p role="alert">{t('This location is unavailable or read-only.')}</p>}
      {root && root.available_bytes < total && <p role="alert">{t('Selected size exceeds free space. Existing files may reduce the space needed.')}</p>}
      <small>{t('Shared pieces may require some bytes from skipped files.')}</small>
    </>}
    {error && <p role="alert">{error}</p>}
    <div>
      <button type="button" disabled={busy} onClick={onClose}>{t('Leave paused')}</button>
      <button type="button" disabled={busy || !wanted.length || (start && blocked)} onClick={apply}>{t(start ? 'Start selected' : 'Save selection')}</button>
    </div>
  </section>
}
