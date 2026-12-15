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

// Folder boundaries are explicit so "media/" never includes "media-old/".
// Preserve original indexes across skipped padding and collapsed folders.
export function folderContents(files: TorrentFile[], prefix: string) {
  const groups = new Map<string, TorrentFile[]>()
  for (const file of files) {
    const path = file.path.replaceAll('\\', '/')
    if (!path.startsWith(prefix)) continue
    const stop = path.indexOf('/', prefix.length)
    if (stop < 0) continue
    const key = path.slice(0, stop + 1)
    if (!groups.has(key)) groups.set(key, [])
    groups.get(key)!.push(file)
  }
  return [...groups.entries()].sort(([a], [b]) => a.localeCompare(b))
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
  const [chosen, setSkipped] = useState<Set<number> | null>(null)
  const [folder, setFolder] = useState('')
  const [discard, setDiscard] = useState(false)
  const item = useQuery({queryKey: ['staged-review',hash], queryFn: () => api.torrents.get(hash), retry: false, gcTime: 0})
  const currentItem = item.data
  const unavailable = item.isError || !currentItem || currentItem.is_active || currentItem.finalizing
  async function stillPaused() {
    const current = await api.torrents.get(hash)
    if (!currentItem || current.hash !== hash || current.creation_date !== currentItem.creation_date ||
        current.directory !== currentItem.directory || current.is_active || current.finalizing)
      throw new Error('Entry changed')
  }
  async function discardPaused() {
    setBusy(true)
    try {
      await stillPaused()
      await api.torrents.remove(hash, false)
      onClose()
    } catch {
      setError(t('Could not remove this paused entry. Check the library before retrying.'))
    } finally {
      void client.invalidateQueries({ queryKey: ['torrents'] })
      setBusy(false)
    }
  }
  const [error, setError] = useState('')
  const query = useQuery({
    queryKey: ['pick-files', hash], queryFn: () => api.torrents.files(hash), gcTime: 0,
    refetchInterval: q => q.state.data?.length ? false : 1800,
    refetchOnWindowFocus: false, retry: false,
  })
  const { data: storage } = useQuery({ queryKey: ['storage'], queryFn: api.storage, retry: false })
  const files = query.data ?? []
  const skipped = chosen ?? new Set(files.filter(f => f.priority === 0).map(f => f.index))
  const matches = files.filter(file => file.path.replaceAll('\\', '/').startsWith(folder) &&
    file.path.toLocaleLowerCase().includes(filter.toLocaleLowerCase()))
  const folders = folderContents(matches, folder)
  function browse(path: string) { setFolder(path); setLimit(100) }
  const wanted = files.filter(file => !skipped.has(file.index))
  const total = wanted.reduce((sum, f) => sum + f.size_bytes, 0)
  const root = destination(storage?.roots ?? [], currentItem?.directory || path)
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
      await stillPaused()
      // Read back current priorities after partial failures and retries.
      const current = await api.torrents.files(hash)
      if (current.length !== files.length || current.some((f, i) => f.index !== files[i].index || f.path !== files[i].path)) {
        await query.refetch()
        setSkipped(null)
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
      if (start) { await stillPaused(); await api.torrents.start(hash) }
      onClose()
    } catch {
      setError(t('Could not confirm all changes. Check the torrent before retrying.'))
    } finally {
      void client.invalidateQueries({ queryKey: ['torrents'] })
      setBusy(false)
    }
  }
  return <section className="tng-picker">
    {currentItem && <div><strong><bdi>{currentItem.name}</bdi></strong><br/><small><bdi>{currentItem.directory}</bdi></small></div>}
    {unavailable && !item.isLoading && <p role="alert">{t('Review is unavailable. Check whether this torrent was started or removed elsewhere.')}</p>}
    <p>{t('Added paused. Closing this window leaves the torrent in your library.')}</p>
    {!files.length && <p role="status">{t(query.isError ? 'File details unavailable. Retrying…' : 'Waiting for file names from peers. No payload will start automatically.')}</p>}
    {files.length > 0 && <>
      <input autoFocus type="search" placeholder={t('Filter files')} aria-label={t('Filter files')} value={filter}
        onChange={e => { setFilter(e.target.value); setLimit(100) }} />
      <div>
        <button type="button" disabled={busy} onClick={() => toggle(matches, false)}>{t('Select matches')}</button>
        <button type="button" disabled={busy} onClick={() => toggle(matches, true)}>{t('Skip matches')}</button>
      </div>
      {folder && <div>
        <button type="button" onClick={() => browse('')}>{t('All files')}</button>
        <button type="button" onClick={() => browse(folder.slice(0, folder.lastIndexOf('/', folder.length - 2) + 1))}>{t('Up one folder')}</button>
        <bdi>{folder}</bdi>
      </div>}
      <div className="tng-picker-list">
        {folders.slice(0, limit).map(([name, children]) => {
          const count = children.filter(f => !skipped.has(f.index)).length
          return <div key={name} className="tng-picker-branch">
            <button type="button" onClick={() => browse(name)}><bdi>{name.slice(folder.length)}</bdi> ›</button>
            <small>{count} / {children.length}</small>
            <button type="button" disabled={busy} onClick={() => toggle(children, count === children.length)}>{t(count === children.length ? 'Skip folder' : 'Select folder')}</button>
          </div>
        })}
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
      <button type="button" disabled={busy} onClick={onClose}>{t(unavailable ? 'Skip review' : 'Leave paused')}</button>
      {!unavailable && <button type="button" disabled={busy} onClick={() => setDiscard(!discard)}>{t(discard ? 'Cancel' : 'Discard…')}</button>}
      <button type="button" disabled={busy || Boolean(unavailable) || !wanted.length || (start && blocked)} onClick={apply}>{t(start ? 'Start selected' : 'Save selection')}</button>
    </div>
    {discard && !unavailable && <div role="group">
      <span>{t('Remove this entry? Existing files will stay on disk.')}</span>
      <button type="button" disabled={busy} onClick={() => void discardPaused()}>{t('Remove torrent (keep files)')}</button>
    </div>}
  </section>
}
