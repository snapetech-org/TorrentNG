import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../api/client'
import { useDialogFocus } from '../hooks/useDialogFocus'
import { useInterfaceLanguage } from '../lib/interfaceLocale'

interface Props {
  hashes: string[]
  onClose: () => void
}

export function bytesPerSecond(text: string) {
  const n = Number(text)
  if (!text.trim() || n < 0 || !Number.isFinite(n) || n > 2 ** 40 || (n !== 0 && n < 1 / 1024)) {
    throw new Error('invalid speed')
  }
  return Math.round(n * 1024)
}

export function SpeedDialog({ hashes, onClose }: Props) {
  const { t } = useInterfaceLanguage()
  const client = useQueryClient()
  const [busy, setBusy] = useState(false)
  const dialogRef = useDialogFocus(() => { if (!busy) onClose() })
  const [single, setSingle] = useState(false)
  const [notice, setNotice] = useState('')
  const [down, setDown] = useState<string>()
  const [up, setUp] = useState<string>()
  const [enabled, setEnabled] = useState<boolean>()
  const query = useQuery({
    queryKey: ['speed', single ? hashes[0] : 'global'], gcTime: 0, refetchOnWindowFocus: false,
    queryFn: async () => single ? { ...await api.torrents.limits(hashes[0]), speed_limits_mode: true } : api.transferLimits(),
  })
  const actual = query.data
  const valueDown = down ?? String((actual?.download_limit ?? 0) / 1024)
  const valueUp = up ?? String((actual?.upload_limit ?? 0) / 1024)
  const mode = enabled ?? actual?.speed_limits_mode ?? false

  async function save() {
    setBusy(true)
    try {
      const limits = { download_limit: bytesPerSecond(valueDown), upload_limit: bytesPerSecond(valueUp) }
      if (single) await api.torrents.setRates(hashes[0], limits)
      else await api.setTransferLimits({ ...limits, speed_limits_mode: mode })
      const read = await query.refetch()
      if (!read.isSuccess || (read.data?.download_limit ?? 0) !== limits.download_limit ||
          (read.data?.upload_limit ?? 0) !== limits.upload_limit || (!single && read.data?.speed_limits_mode !== mode)) {
        throw new Error('mismatch')
      }
      void client.invalidateQueries({queryKey: ['torrents']})
      setNotice(t('Saved and confirmed by the server.'))
    } catch {
      setNotice(t('Could not confirm these limits. Check the values and your access.'))
    } finally { setBusy(false) }
  }

  async function move(order: string) {
    setBusy(true)
    try {
      await api.torrents.moveQueue(hashes, order)
      void client.invalidateQueries({queryKey: ['torrents']})
      setNotice(t('Queue order saved. Active transfers keep running.'))
    } catch { setNotice(t('Could not save the queue order.')) }
    finally { setBusy(false) }
  }
  return <div className="tng-modal-backdrop tng-speed-backdrop">
    <section ref={dialogRef} role="dialog" aria-modal="true" aria-labelledby="speed-title" className="tng-modal tng-picker tng-speed">
      <h2 id="speed-title">{t('Speed and queue')}</h2>
      {hashes.length === 1 && <div>{[false, true].map(scope =>
        <button type="button" aria-pressed={scope === single} key={String(scope)} disabled={busy}
          onClick={() => {
            if (scope === single) return
            setDown(undefined); setUp(undefined); setEnabled(undefined); setNotice(''); setSingle(scope)
          }}>{t(scope ? 'Selected torrent' : 'All transfers')}</button>)}</div>}
      {query.isError && <p role="alert">{t('Could not read current limits.')}</p>}
      {actual && <>
        {!single && <label><input type="checkbox" checked={mode} disabled={busy}
          onChange={e => { setEnabled(e.target.checked); setNotice('') }} /> {t('Use custom speed limits')}</label>}
        <label>{t('Download (KiB/s)')}<input disabled={busy} type="number" min={0} step="any" value={valueDown}
          onChange={e => { setDown(e.target.value); setNotice(''); setEnabled(true) }} /></label>
        <label>{t('Upload (KiB/s)')}<input disabled={busy} type="number" min={0} step="any" value={valueUp}
          onChange={e => { setUp(e.target.value); setNotice(''); setEnabled(true) }} /></label>
        <small>{t(single ? 'Zero removes this torrent’s extra limit. Global limits still apply.' :
          'Zero follows the server defaults. Turning custom limits off restores both defaults.')}</small>
        <button disabled={busy} onClick={save}>{t('Save limits')}</button>
      </>}
      {hashes.length > 0 && <>
        <strong>{t('Move {count} in queue', {count: hashes.length})}</strong>
        <div>{['top', 'up', 'down', 'bottom'].map((order, i) =>
          <button key={order} disabled={busy} onClick={() => move(order)}>{t(['First', 'Up', 'Down', 'Last'][i])}</button>)}</div>
      </>}
      {notice && <p role="status">{notice}</p>}
      <button onClick={onClose} disabled={busy}>{t('Close')}</button>
    </section>
  </div>
}
