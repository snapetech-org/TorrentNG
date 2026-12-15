import { useState } from 'react'
import type { EngineDiagnostics } from '../api/client'
import { useInterfaceLanguage } from '../lib/interfaceLocale'

const labels = {
  build: 'Client and versions',
  features: 'Supported controls',
  incoming: 'Listener health and handshake counts',
} as const
type Section = keyof typeof labels
const sections = Object.keys(labels) as Section[]
const controls = [
  'supports_tags', 'supports_categories', 'supports_file_priority', 'supports_tracker_edit',
  'supports_recheck', 'supports_torrent_export', 'supports_peer_add', 'supports_queue_order',
  'supports_per_torrent_limits', 'supports_global_limits', 'supports_share_limits',
  'supports_location_update', 'supports_torrent_rename', 'supports_file_rename',
] as const

function version(value: unknown) {
  return typeof value === 'string' && /^v?\d{1,5}(?:\.\d{1,5}){1,3}$/.test(value) ? value : null
}

function count(value: unknown) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}

// Project only known fields into fresh primitives. Never pass a server object,
// error detail, raw capability key, or arbitrary version string to an export.
export function supportSnapshot({ backend, provenance }: EngineDiagnostics) {
  const hello = backend.inbound_handshakes
  const listener = backend.peer_listener_healthy
  return {
    build: {
      engine: ['torrentng', 'rtorrent', 'qbittorrent', 'transmission', 'deluge'].includes(backend.type)
        ? backend.type : 'other',
      daemon: version(provenance?.daemon_version),
      sidecar: version(provenance?.sidecar_version),
      rtorrent: version(provenance?.rtorrent_version),
      libtorrent: version(provenance?.libtorrent_version),
    },
    features: Object.fromEntries(controls.map(key => {
      const value = backend.capabilities?.[key]
      return [key, typeof value === 'boolean' ? value : null]
    })),
    incoming: {
      listener_healthy: typeof listener === 'boolean' ? listener : null,
      tcp4: count(hello?.tcp4), tcp6: count(hello?.tcp6),
      utp4: count(hello?.utp4), utp6: count(hello?.utp6),
    },
  }
}

export function SupportReport({ data }: { data: EngineDiagnostics }) {
  const { t } = useInterfaceLanguage()
  const [snapshot, setSnapshot] = useState<ReturnType<typeof supportSnapshot>>()
  const [selected, setSelected] = useState<Section[]>(['build', 'features'])
  const [status, setStatus] = useState<'copying' | 'copied' | 'manual'>()
  const preview = snapshot && selected.length ? JSON.stringify(Object.fromEntries(
    sections.filter(key => selected.includes(key)).map(key => [key, snapshot[key]]),
  ), null, 2) : ''
  const busy = status === 'copying'

  async function copy() {
    setStatus('copying')
    try {
      await navigator.clipboard.writeText(preview)
      setStatus('copied')
    } catch { setStatus('manual') }
  }

  return <section className="tng-incoming tng-report">
    <button type="button" className="tng-picker-open" aria-expanded={!!snapshot} disabled={busy}
      onClick={() => {
        setSnapshot(snapshot ? undefined : supportSnapshot(data))
        setSelected(['build', 'features'])
        setStatus(undefined)
      }}>{t(snapshot ? 'Close support report' : 'Prepare support report')}</button>
    {snapshot && <>
      <p>{t('Review this snapshot before sharing. Nothing is uploaded. Unknown values appear as null. Reopen for a new snapshot.')}</p>
      <fieldset disabled={busy}>
        <legend>{t('Include in support report')}</legend>
        {sections.map(key => <label key={key}>
          <input type="checkbox" checked={selected.includes(key)} onChange={event => {
            setStatus(undefined)
            setSelected(event.target.checked ? [...selected, key] : selected.filter(entry => entry !== key))
          }} /> {t(labels[key])}
        </label>)}
      </fieldset>
      {preview ? <>
        <textarea dir="ltr" aria-label={t('Support report preview')} readOnly rows={9} value={preview}
          onFocus={event => event.target.select()} />
        <button type="button" className="tng-picker-open" disabled={busy}
          onClick={() => void copy()}>{t('Copy report')}</button>
      </> : <p>{t('Select at least one section.')}</p>}
      <div role="status">
        {status === 'copied' && t('Report copied.')}
        {status === 'manual' && t('Select the preview and copy the text manually.')}
      </div>
    </>}
  </section>
}
