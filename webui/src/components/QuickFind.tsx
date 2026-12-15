import { useEffect, useState, type KeyboardEvent } from 'react'
import { useQuery } from '@tanstack/react-query'
import { api, type TorrentSummary } from '../api/client'
import { useDialogFocus } from '../hooks/useDialogFocus'
import { useInterfaceLanguage } from '../lib/interfaceLocale'

interface Props {
  onClose: () => void
  onOpen: (item: TorrentSummary) => void
  actions: { label: string; run: () => void }[]
}

export function QuickFind({ onClose, onOpen, actions }: Props) {
  const { t } = useInterfaceLanguage()
  const ref = useDialogFocus(onClose)
  const [input, setInput] = useState('')
  const [term, setTerm] = useState('')
  const text = input.trim()

  useEffect(() => {
    const timer = window.setTimeout(() => setTerm(text), 180)
    return () => window.clearTimeout(timer)
  }, [text])
  const result = useQuery({
    queryKey: ['quick-find', term], enabled: term !== '' && text === term, gcTime: 0,
    retry: false, refetchOnWindowFocus: false,
    queryFn: () => api.torrents.list({filter: term, sort: 'name', dir: 'asc', limit: 10}),
  })
  const rows = text && text === term ? result.data?.torrents ?? [] : []
  const matches = actions.filter(a => a.label.toLocaleLowerCase().includes(text.toLocaleLowerCase()))

  function navigate(e: KeyboardEvent) {
    if (e.nativeEvent.isComposing) return
    const entries = Array.from(ref.current?.querySelectorAll<HTMLElement>('input, button[data-entry]') ?? [])
    if (e.key === 'Enter' && e.target === entries[0]) {
      if (!text || (result.isSuccess && text === term)) entries[1]?.click()
    } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      e.preventDefault()
      const i = entries.indexOf(e.target as HTMLElement)
      entries[(i + (e.key === 'ArrowUp' ? -1 : 1) + entries.length) % entries.length]?.focus()
    }
  }

  return <div className="tng-modal-backdrop tng-speed-backdrop"
    onClick={e => { if (e.target === e.currentTarget) onClose() }}>
    <div role="dialog" ref={ref} aria-modal="true" aria-labelledby="find-heading"
      className="tng-modal tng-picker tng-speed tng-find" onKeyDown={navigate}>
      <h2 id="find-heading">{t('Find a torrent or action')}</h2>
      <input type="search" data-dialog-initial-focus maxLength={256} value={input} autoComplete="off"
        onChange={e => setInput(e.target.value)} spellCheck={false} aria-labelledby="find-heading"
        placeholder={t('Search this server')} />
      <small role="status">{!text ? t('Type to search beyond this view. Use ↑ and ↓ to move and Enter to open.') :
        text !== term || result.isPending ? t('Searching…') : result.isError ? t('Could not search this server.') :
        t('Showing {count} of {total} torrents', { count: rows.length, total: result.data.total })}</small>
      {rows.map(row => <button type="button" key={row.hash} data-entry onClick={() => { onClose(); onOpen(row) }}>
        <bdi dir="auto" lang="und">{row.name}</bdi><small dir="ltr">{row.hash.slice(0, 12)}</small>
      </button>)}
      {matches.length > 0 && <strong>{t('Actions')}</strong>}
      {matches.map(action => <button type="button" key={action.label} data-entry
        onClick={() => { onClose(); action.run() }}>{action.label}</button>)}
      <button type="button" onClick={onClose}>{t('Close')}</button>
    </div>
  </div>
}
