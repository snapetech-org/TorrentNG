import { useEffect, useState } from 'react'
import { api, type HandshakeCounts, type BackendInfo } from '../api/client'
import { useInterfaceLanguage } from '../lib/interfaceLocale'

const keys = ['tcp4','tcp6','utp4','utp6'] as const
const labels = ['TCP IPv4','TCP IPv6','µTP IPv4','µTP IPv6']
export function countsSince(start: HandshakeCounts, end: HandshakeCounts) {
  if (!start.listen_port || start.listen_port !== end.listen_port || start.since_ms !== end.since_ms) return
  const counts = keys.map(key => end[key] - start[key])
  if (counts.some(value => !Number.isSafeInteger(value) || value < 0)) return
  return counts
}

interface Reading { initial: HandshakeCounts; start: number; last: HandshakeCounts; elapsed: number }

export function IncomingCheck({backend}: {backend: BackendInfo}) {
  const { t } = useInterfaceLanguage()
  const [reading, setReading] = useState<Reading>()
  const [state, setState] = useState<'idle'|'starting'|'watching'|'done'|'unknown'>('idle')
  const watching = state === 'watching' || state === 'starting'
  useEffect(() => {
    if (!watching) return
    let cancelled = false
    let timer: number
    let prior: Reading | undefined
    async function sample() {
      try {
        const { backend: current } = await api.engine()
        if (cancelled) return
        const last = current.inbound_handshakes
        if (!last?.listen_port || !current.peer_listener_healthy || !countsSince(prior?.initial ?? last, last)) {
          setState('unknown')
          return
        }
        const now = performance.now()
        const elapsed = prior ? Math.round((now - prior.start) / 1000) : 0
        const next: Reading = {initial: prior?.initial ?? last, start: prior?.start ?? now, last, elapsed}
        prior = next
        setReading(next)
        setState(elapsed >= 60 ? 'done' : 'watching')
        if (elapsed < 60) timer = window.setTimeout(sample, 5000)
      } catch { if (!cancelled) setState('unknown') }
    }
    void sample()
    return () => { cancelled = true; window.clearTimeout(timer) }
  }, [watching])
  const current = backend.inbound_handshakes
  if (!current) return null
  const changes = reading && countsSince(reading.initial, reading.last)
  return <section className="tng-incoming">
    <strong>{t('Incoming connections')}</strong>
    <div>{backend.peer_listener_healthy && current.listen_port ?
      t('Listening on port {port}', {port: String(current.listen_port)}) :
      t('Listener unavailable. Check the configured port and restart the engine if needed.')}</div>
    <p>{t('Watch for incoming BitTorrent handshakes while a torrent is active. No external test service is contacted. Local peers count too.')}</p>
    <button type="button" className="tng-picker-open" disabled={!watching && !(backend.peer_listener_healthy && current.listen_port)}
      onClick={() => { setReading(undefined); setState(watching ? 'idle' : 'starting') }}>
      {t(watching ? 'Stop watching' : 'Watch for 60 seconds')}</button>
    {reading && changes && state !== 'unknown' && <div>
      <p>{t('New handshakes over {seconds} seconds', {seconds: reading.elapsed})}</p>
      {changes.map((count, i) => <div key={keys[i]}>{labels[i]} · {count}</div>)}
    </div>}
    <div role="status">
      {state === 'unknown' && t('The listener changed or could not be checked. Try again.')}
      {state === 'done' && changes && t(changes.some(Boolean) ?
        'Incoming traffic reached this engine. Public reachability and VPN routing are still unknown.' :
        'No incoming handshakes were observed. There may be no other peers. Check the listening port, firewall and router or VPN forwarding settings.')}
    </div>
  </section>
}
