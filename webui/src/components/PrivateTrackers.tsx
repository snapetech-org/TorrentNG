import { useState, type CSSProperties } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../api/client'
import { rotateTrackers, type Outcome, type Review } from '../api/trackerRotation'
import { LocalizedText } from '../lib/LocalizedText'
import { useInterfaceLanguage } from '../lib/interfaceLocale'

interface Props {
  hashes: string[]
  busy: boolean
  setBusy: (busy: boolean) => void
  inputStyle: CSSProperties
  buttonStyle: (color: string, disabled: boolean) => CSSProperties
}

export function PrivateTrackers(props: Props) {
  const { data } = useQuery({ queryKey: ['engine'], queryFn: api.engine, staleTime: 2000 })
  if (data?.backend?.type !== 'torrentng') return null
  // Replacing the selection must discard credentials and any pending review.
  return <Rotation key={props.hashes.join(',')} {...props} />
}

function Rotation({ hashes, busy, setBusy, inputStyle, buttonStyle }: Props) {
  const qc = useQueryClient()
  const { t, textProps } = useInterfaceLanguage()
  const [from, setFrom] = useState('')
  const [to, setTo] = useState('')
  const [review, setReview] = useState<Review>()
  const [outcome, setOutcome] = useState<Outcome>()
  const [failure, setFailure] = useState<'preview' | 'apply'>()
  const eligible = window.isSecureContext && hashes.length > 0 && hashes.length <= 256
  const disabled = busy || !eligible || !from || !to || from === to
  function reset() {
    setReview(undefined)
    setOutcome(undefined)
    setFailure(undefined)
  }
  async function submit(confirm?: string) {
    if (disabled) return
    setBusy(true)
    reset()
    try {
      const result = await rotateTrackers({ from, to, hashes }, confirm)
      if ('receipt' in result) setReview(result)
      else setOutcome(result)
    } catch {
      // The server can commit part of a batch before an interruption.
      setFailure(confirm ? 'apply' : 'preview')
    } finally {
      if (confirm) {
        setFrom('')
        setTo('')
        for (const key of ['torrents', 'trackers', 'tracker-health']) void qc.invalidateQueries({ queryKey: [key] })
      }
      setBusy(false)
    }
  }
  return <details className="tng-form-card" style={{ padding: 10, borderRadius: 7, border: '1px solid var(--border)', background: 'var(--surface)', fontSize: 12 }}
    onToggle={e => { if (!e.currentTarget.open && !busy) { reset(); setFrom(''); setTo('') } }}>
    <summary onClick={e => { if (busy) e.preventDefault() }} style={{ cursor: 'pointer', fontWeight: 700, color: 'var(--text)' }}><LocalizedText source="Private trackers" /></summary>
    <div style={{ display: 'grid', gap: 8, marginTop: 10, color: 'var(--muted)', overflowWrap: 'anywhere' }}>
      <LocalizedText source="Use a secure connection and select 1–256 private torrents. Both HTTPS URLs must use the same host and port. Each change is saved separately." />
      {eligible && <>
        {(['Tracker URL', 'New tracker URL'] as const).map((label, i) => <label key={label}>
          <LocalizedText source={label} />
          <input type="password" dir="ltr" autoComplete="new-password" spellCheck={false} maxLength={4096} value={i ? to : from}
            disabled={busy} style={{ ...inputStyle, marginTop: 4 }} onChange={e => { reset(); (i ? setTo : setFrom)(e.target.value) }} />
        </label>)}
        {!review && <button type="button" disabled={disabled} style={buttonStyle('var(--accent)', disabled)} onClick={() => submit()}>
          <LocalizedText source="Preview" />
        </button>}
        {review && <>
          <div role="status"><bdi dir="ltr">{review.site}:{review.port}</bdi> · <LocalizedText source="Affected torrents" /> ({review.selection.length})</div>
          <div tabIndex={0} role="region" aria-label={t('Affected torrents')} {...textProps('Affected torrents')} style={{ maxHeight: 165, overflowY: 'auto' }}>
            {review.selection.map(row => <div key={row.hash}>
              <code dir="ltr">{row.hash}</code> · <LocalizedText source="Tier {tier}" parameters={{ tier: row.tier }} /> · <LocalizedText source="Trackers" /> ({row.trackers})
            </div>)}
          </div>
          <button type="button" disabled={disabled} style={buttonStyle('var(--accent)', disabled)} onClick={() => submit(review.receipt)}>
            <LocalizedText source="Apply tracker changes" />
          </button>
        </>}
        {outcome && <div role={outcome.inspect ? 'alert' : 'status'}>
          <LocalizedText source="Applied: {count}" parameters={{ count: outcome.applied.length }} />
          {outcome.inspect && <>
            <p><LocalizedText source="Check the current trackers before retrying. Some changes may have been saved." /></p>
            <code dir="ltr">{outcome.inspect}</code>
            <details><summary><LocalizedText source="Applied" /></summary>{outcome.applied.map(h => <div key={h} dir="ltr">{h}</div>)}</details>
          </>}
        </div>}
        {failure === 'preview' && <div role="alert"><LocalizedText source="Preview failed. Check that each private torrent uses the exact old URL once." /></div>}
        {failure === 'apply' && <div role="alert"><LocalizedText source="Check the current trackers before retrying. Some changes may have been saved." /></div>}
      </>}
    </div>
  </details>
}
