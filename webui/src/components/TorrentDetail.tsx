import { selectionProgress } from '../lib/fileProgress'
import { SharedFiles, TransferInsights, useRemovalImpact } from './TransferInsights'
import { SwarmSwitchPanel } from './SwarmSwitchPanel'
import { LocalizedErrorText, LocalizedText } from '../lib/LocalizedText'
import { interfaceTextProps, translateInterface } from '../lib/interfaceLocale'
import { formatRegionalNumber, getRegionalLocale } from '../lib/localeFormat'
import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api, isFinalizing } from '../api/client'
import type { TorrentSummary } from '../api/client'
import { TrackerUrl } from '../lib/maskUrl'
import { DetailDockControls, type DetailPosition } from './DetailDockControls'

function fmtSize(bytes: number): string {
  if (bytes >= 1e12) return formatRegionalNumber(bytes / 1e12, { maximumFractionDigits: 2 }) + ' TB'
  if (bytes >= 1e9) return formatRegionalNumber(bytes / 1e9, { maximumFractionDigits: 2 }) + ' GB'
  if (bytes >= 1e6) return formatRegionalNumber(bytes / 1e6, { maximumFractionDigits: 1 }) + ' MB'
  return formatRegionalNumber(bytes / 1e3, { maximumFractionDigits: 0 }) + ' KB'
}

function fmtDate(ts: number): string {
  if (!ts) return '—'
  return new Date(ts * 1000).toLocaleString(getRegionalLocale())
}

function fmtSpeed(bps: number): string {
  if (!bps) return `${formatRegionalNumber(0)} B/s`
  return `${fmtSize(bps)}/s`
}

interface Props {
  torrent: TorrentSummary
  onClose: () => void
  autoDisplay: boolean
  onAutoDisplayChange: (enabled: boolean) => void
  position: DetailPosition
  onPositionChange: (position: DetailPosition) => void
}

const LABEL: React.CSSProperties = {
  fontSize: 10, fontWeight: 600, letterSpacing: '0.06em',
  textTransform: 'uppercase' as const, color: 'var(--faint)', marginBottom: 2,
}
const VALUE: React.CSSProperties = {
  fontSize: 12, color: 'var(--text)', wordBreak: 'break-all' as const, marginBottom: 12,
}
const MONO: React.CSSProperties = {
  ...VALUE, fontFamily: 'monospace', fontSize: 11, color: 'var(--muted)',
}

function ActionBtn({
  label, color, onClick, disabled,
}: { label: string; color: string; onClick: () => void; disabled?: boolean }) {
  return (
    <button type="button" onClick={onClick} disabled={disabled} style={{
      background: 'var(--surface-2)',
      // NOTE: color is a var(--token) reference, not a hex string - a
      // "${color}55" suffix (previously used here) is not valid CSS and the
      // whole border declaration would be silently dropped by the browser.
      // color-mix() is the correct way to apply alpha/tinting to a CSS
      // variable. The text color is blended further toward --text so it
      // clears the 4.5:1 AA contrast ratio against --surface-2 (the raw
      // accent tint alone measured 4.39:1 in the default theme).
      border: `1px solid color-mix(in srgb, ${color} 42%, var(--border))`,
      borderRadius: 4,
      color: `color-mix(in srgb, ${color} 82%, var(--text))`,
      padding: '3px 9px',
      fontSize: 11,
      cursor: disabled ? 'not-allowed' : 'pointer',
      opacity: disabled ? 0.5 : 1,
    }}><LocalizedText source={label} /></button>
  )
}

export function TorrentDetail({ torrent: t, onClose, autoDisplay, onAutoDisplayChange, position, onPositionChange }: Props) {
  const qc = useQueryClient()
  const [busy, setBusy] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const impact = useRemovalImpact(confirmDelete ? t.hash : undefined)
  const [editingPath, setEditingPath] = useState(false)
  const [savePath, setSavePath] = useState(t.directory || '')
  const [newTracker, setNewTracker] = useState('')
  const [error, setError] = useState<string | null>(null)

  const { data: trackers, isLoading: trackersLoading, error: trackersError } = useQuery({
    queryKey: ['trackers', t.hash],
    queryFn: () => api.torrents.trackers(t.hash),
    staleTime: 2_000,
    refetchInterval: 5_000,
  })

  const { data: files, isLoading: filesLoading, error: filesError } = useQuery({
    queryKey: ['files', t.hash],
    queryFn: () => api.torrents.files(t.hash),
    staleTime: 2_000,
    refetchInterval: 5_000,
  })

  async function doAction(fn: () => Promise<void>) {
    setBusy(true)
    setError(null)
    try {
      await fn()
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Torrent action failed.')
    } finally {
      setBusy(false)
    }
  }

  async function remove(deleteFiles: boolean) {
    setBusy(true)
    setError(null)
    try {
      await api.torrents.remove(t.hash, deleteFiles)
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Delete failed.')
    } finally {
      setBusy(false)
    }
  }

  async function saveLocation() {
    const next = savePath.trim()
    if (!next) return
    await doAction(async () => {
      await api.torrents.update(t.hash, { save_path: next })
      setEditingPath(false)
    })
  }

  async function addTracker() {
    const url = newTracker.trim()
    if (!url) return
    await doAction(async () => {
      await api.torrents.patchTrackers(t.hash, { add: [url] })
      setNewTracker('')
      qc.invalidateQueries({ queryKey: ['trackers', t.hash] })
    })
  }

  async function removeTracker(url: string) {
    await doAction(async () => {
      await api.torrents.patchTrackers(t.hash, { remove: [url] })
      qc.invalidateQueries({ queryKey: ['trackers', t.hash] })
    })
  }

  const selection = selectionProgress(files)
  const progress = selection && selection.done !== null
    ? selection.wanted ? 100 * selection.done / selection.wanted : 0
    : t.size_bytes > 0 ? (t.bytes_done / t.size_bytes) * 100 : 0
  const partial = selection && selection.verified !== null && selection.verified < selection.total
  const ratio = formatRegionalNumber(t.ratio / 1000, { minimumFractionDigits: 3, maximumFractionDigits: 3 })
  const tags = t.tags ? t.tags.split(',').filter(Boolean) : []
  const canStop = t.state !== 0
  const state = t.state === 3
    ? { label: 'Error', color: 'var(--danger)' }
    : t.state === 0
      ? { label: 'Stopped', color: 'var(--faint)' }
      : t.state === 2
        ? { label: 'Checking', color: 'var(--warning)' }
        : t.state === 4
          ? { label: 'Metadata', color: 'var(--muted)' }
      : t.complete && t.is_active
        ? { label: partial ? 'Sharing selected files' : 'Seeding', color: 'var(--success)' }
        : isFinalizing(t)
          ? { label: 'Finalizing', color: 'var(--warning)' }
        : !t.complete && t.is_active
          ? { label: 'Downloading', color: 'var(--accent)' }
          : { label: 'Queued', color: 'var(--muted)' }

  return (
    <aside className="torrent-detail" data-position={position} aria-labelledby="torrent-detail-title" style={{
      width: 340, background: 'var(--bg)',
      display: 'flex', flexDirection: 'column', flexShrink: 0, fontSize: 12,
    }}>
      {/* Header */}
      <div style={{
        padding: '10px 14px', borderBottom: '1px solid var(--border)',
        display: 'flex', alignItems: 'flex-start', gap: 8,
      }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <h2 id="torrent-detail-title" style={{ margin: 0, display: 'block', fontWeight: 700, fontSize: 13, color: 'var(--text)', lineHeight: 1.3, overflowWrap: 'anywhere' }}>
            <bdi dir="auto" lang="und">{t.name}</bdi>
          </h2>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 7 }}>
            <Pill color={state.color}><LocalizedText source={state.label} /></Pill>
            {t.complete && <Pill color="var(--success)"><LocalizedText source="Complete" /></Pill>}
            {t.down_rate > 0 && <Pill color="var(--accent)"><span role="img" aria-label={translateInterface('Download speed')} {...interfaceTextProps('Download speed')}>↓</span> {fmtSpeed(t.down_rate)}</Pill>}
            {t.up_rate > 0 && <Pill color="var(--success)"><span role="img" aria-label={translateInterface('Upload speed')} {...interfaceTextProps('Upload speed')}>↑</span> {fmtSpeed(t.up_rate)}</Pill>}
          </div>
        </div>
        <DetailDockControls position={position} onChange={onPositionChange} />
        <button type="button" onClick={onClose} title={translateInterface("Hide details")} aria-label={translateInterface("Hide details")} style={{
          background: 'var(--surface-2)', border: '1px solid var(--border-strong)', borderRadius: 5,
          cursor: 'pointer', color: 'var(--muted)', fontSize: 16, lineHeight: 1,
          width: 28, height: 28, padding: 0, flexShrink: 0,
        }} {...interfaceTextProps("Hide details")}>×</button>
      </div>

      <label style={{
        padding: '8px 14px', borderBottom: '1px solid var(--border)',
        display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12,
        color: 'var(--muted)', fontSize: 11,
      }}>
        <span><LocalizedText source="Auto-display details on selection" /></span>
        <input
          type="checkbox"
          aria-label={translateInterface("Automatically show details when a torrent is selected")}
          checked={autoDisplay}
          onChange={e => onAutoDisplayChange(e.target.checked)}
          style={{ accentColor: 'var(--accent)', cursor: 'pointer', flexShrink: 0 }}
        {...interfaceTextProps("Automatically show details when a torrent is selected")} />
      </label>

      <div style={{
        padding: '6px 14px', borderBottom: '1px solid var(--border)',
        display: 'flex', justifyContent: 'flex-end',
      }}>
        <button type="button" onClick={onClose} style={{
          background: 'transparent', border: '1px solid var(--border-strong)', borderRadius: 5,
          color: 'var(--muted)', padding: '3px 9px', fontSize: 11, cursor: 'pointer',
        }}><LocalizedText source="Hide panel" /></button>
      </div>

      <SwarmSwitchPanel key={t.hash} hash={t.hash} onRemoved={onClose} />

      {/* Action buttons */}
      <div style={{
        padding: '8px 14px', borderBottom: '1px solid var(--border)',
        display: 'flex', flexWrap: 'wrap', gap: 6,
      }}>
        {canStop
          ? <ActionBtn label="Stop"      color="var(--muted)" disabled={busy} onClick={() => doAction(() => api.torrents.stop(t.hash))} />
          : <ActionBtn label="Start"     color="var(--success)" disabled={busy} onClick={() => doAction(() => api.torrents.start(t.hash))} />
        }
        <ActionBtn label="Recheck"    color="var(--warning)" disabled={busy} onClick={() => doAction(() => api.torrents.recheck(t.hash))} />
        <ActionBtn label="Reannounce" color="var(--accent)" disabled={busy} onClick={() => doAction(() => api.torrents.reannounce(t.hash))} />
        <ActionBtn label="Delete"     color="var(--danger)" disabled={busy} onClick={() => setConfirmDelete(true)} />
      </div>

      {/* Delete confirmation */}
      {error && (
        <div role="alert" aria-live="assertive" style={{
          padding: '7px 14px', borderBottom: '1px solid var(--danger)',
          background: 'color-mix(in srgb, var(--danger) 10%, var(--panel))',
          color: 'var(--danger)', fontSize: 11, overflowWrap: 'anywhere',
        }}>
          <LocalizedErrorText message={error} />
        </div>
      )}

      {confirmDelete && (
        <div role="alertdialog" aria-label={translateInterface('Delete {name}', { name: `\u2068${t.name}\u2069` })} {...interfaceTextProps('Delete {name}')} aria-describedby="torrent-detail-delete-description" style={{
          padding: '10px 14px', background: 'color-mix(in srgb, var(--danger) 12%, var(--panel))', borderBottom: '1px solid var(--danger)',
          fontSize: 12,
        }}>
          <SharedFiles impact={impact.data} />
          <div id="torrent-detail-delete-description" style={{ color: 'var(--danger)', marginBottom: 8 }}>
            <LocalizedText source="Delete “{name}”?" parameters={{ name: t.name }} undParameters={['name']} />
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button type="button" disabled={busy} onClick={() => remove(false)} style={{
              background: 'color-mix(in srgb, var(--danger) 18%, var(--surface-2))', border: 'none', borderRadius: 4,
              color: 'var(--danger)', padding: '3px 10px', fontSize: 11,
              cursor: busy ? 'not-allowed' : 'pointer', opacity: busy ? 0.55 : 1,
            }}><LocalizedText source="Remove torrent (keep files)" /></button>
            <button type="button" disabled={busy || impact.isLoading || Boolean(impact.data?.shared_files)} onClick={() => remove(true)} style={{
              background: 'color-mix(in srgb, var(--danger) 28%, var(--surface-2))', border: 'none', borderRadius: 4,
              color: 'var(--danger)', padding: '3px 10px', fontSize: 11,
              cursor: busy ? 'not-allowed' : 'pointer', opacity: busy ? 0.55 : 1,
            }}><LocalizedText source="Delete torrent + files" /></button>
            <button type="button" disabled={busy} onClick={() => setConfirmDelete(false)} style={{
              background: 'none', border: '1px solid var(--border-strong)', borderRadius: 4,
              color: 'var(--faint)', padding: '3px 8px', fontSize: 11,
              cursor: busy ? 'not-allowed' : 'pointer', opacity: busy ? 0.55 : 1,
            }}><LocalizedText source="Cancel" /></button>
          </div>
        </div>
      )}

      {/* Scrollable body */}
      <div style={{ flex: 1, overflowY: 'auto', padding: '14px 14px 0' }}>

        {/* Progress bar */}
        <div style={{ marginBottom: 14 }}>
          <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 4 }}>
            <span style={{ fontSize: 11, color: 'var(--faint)' }}><LocalizedText source={selection && selection.done !== null ? 'Selected files' : 'Progress'} /></span>
            <span style={{ fontSize: 11, color: 'var(--muted)' }}>{formatRegionalNumber(progress, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}%</span>
          </div>
          <div role="progressbar" aria-label={translateInterface('Download progress for {name}', { name: `\u2068${t.name}\u2069` })} {...interfaceTextProps('Download progress for {name}')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.min(100, Math.max(0, progress))} style={{ height: 4, background: 'var(--surface-2)', borderRadius: 2, overflow: 'hidden' }}>
            <div style={{
              width: `${progress}%`, height: '100%',
              background: progress >= 100 ? 'var(--success)' : 'var(--accent)', borderRadius: 2,
            }} />
          </div>
        </div>

        {selection && <div style={{ marginBottom: 12, lineHeight: 1.55 }}>
          {selection.wanted === 0 ? <LocalizedText source="All files are skipped." /> : selection.done === null ?
            <LocalizedText source="Selected size · {size}. Verified totals unavailable." parameters={{size: fmtSize(selection.wanted)}} /> :
            <LocalizedText source="Selected files verified · {done} of {size}" parameters={{done: fmtSize(selection.done), size: fmtSize(selection.wanted)}} />}
          {selection.verified !== null && <div><LocalizedText source="Entire torrent verified · {done} of {size}"
            parameters={{done: fmtSize(selection.verified), size: fmtSize(selection.total)}} /></div>}
        </div>}

        <TransferInsights key={t.hash} hash={t.hash} />
        {/* Stats grid */}
        <div className="tng-two-col" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, marginBottom: 14 }}>
          {[
            ['Size',        fmtSize(t.size_bytes)],
            [selection ? 'Selected size' : 'Downloaded', fmtSize(selection?.wanted ?? t.bytes_done)],
            ['Uploaded',    fmtSize(t.up_total)],
            ['Ratio',       ratio],
            ['Seeds',       String(t.peers_complete)],
            ['Peers',       String(t.peers_connected)],
            ['Added',       fmtDate(t.creation_date)],
            ['Completed',   fmtDate(t.timestamp_finished)],
          ].map(([lbl, val]) => (
            <div key={lbl} className="tng-detail-stat" style={{
              minWidth: 0, background: 'var(--surface)', border: '1px solid var(--border)',
              borderRadius: 6, padding: '7px 8px',
            }}>
              <div style={LABEL}><LocalizedText source={lbl} /></div>
              <div style={{ ...VALUE, marginBottom: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={val} dir="auto" lang={getRegionalLocale() ?? 'und'}><bdi dir="auto" lang={getRegionalLocale() ?? 'und'}>{val}</bdi></div>
            </div>
          ))}
        </div>

        {t.category && (<>
          <div style={LABEL}><LocalizedText source="Category" /></div>
          <div style={VALUE}><bdi dir="auto" lang="und">{t.category}</bdi></div>
        </>)}

        {tags.length > 0 && (<>
          <div style={LABEL}><LocalizedText source="Tags" /></div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 12 }}>
            {tags.map(tag => (
              <span key={tag} style={{
                background: 'var(--surface-2)', color: 'var(--muted)',
                padding: '1px 7px', borderRadius: 10, fontSize: 11,
              }}><bdi dir="auto" lang="und">{tag}</bdi></span>
            ))}
          </div>
        </>)}

        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <div style={{ ...LABEL, flex: 1 }}><LocalizedText source="Save path" /></div>
          {!editingPath && (
            <button
              type="button"
              onClick={() => {
                setSavePath(t.directory || '')
                setEditingPath(true)
              }}
              style={{
                background: 'none', border: '1px solid var(--border-strong)', borderRadius: 4,
                color: 'var(--faint)', padding: '1px 6px', fontSize: 10, cursor: 'pointer',
              }}
            >
              <LocalizedText source="Edit" />
            </button>
          )}
        </div>
        {editingPath ? (
          <div style={{ marginBottom: 12 }}>
            <input
              aria-label={translateInterface("Save path")}
              value={savePath}
              onChange={e => setSavePath(e.target.value)}
              disabled={busy}
              style={{
                width: '100%', boxSizing: 'border-box', background: 'var(--surface)',
                border: '1px solid var(--border-strong)', borderRadius: 4, color: 'var(--text)',
                padding: '5px 7px', fontSize: 11, fontFamily: 'monospace',
              }}
            {...interfaceTextProps("Save path")} />
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 6, marginTop: 6 }}>
              <button
                type="button"
                onClick={() => setEditingPath(false)}
                disabled={busy}
                style={{
                  background: 'none', border: '1px solid var(--border-strong)', borderRadius: 4,
                  color: 'var(--faint)', padding: '3px 8px', fontSize: 11, cursor: 'pointer',
                }}
              >
                <LocalizedText source="Cancel" />
              </button>
              <button
                type="button"
                onClick={saveLocation}
                disabled={busy || !savePath.trim()}
                style={{
                  background: 'var(--accent-soft)', border: '1px solid var(--accent)', borderRadius: 4,
                  color: 'var(--accent-text)', padding: '3px 10px', fontSize: 11,
                  cursor: busy || !savePath.trim() ? 'not-allowed' : 'pointer',
                  opacity: busy || !savePath.trim() ? 0.5 : 1,
                }}
              >
                <LocalizedText source="Save" />
              </button>
            </div>
          </div>
        ) : (
          <div style={{ ...MONO, marginBottom: 12 }}><bdi dir="ltr" lang="und">{t.directory || '—'}</bdi></div>
        )}

        {t.message && (<>
          <div style={LABEL}><LocalizedText source="Message" /></div>
          <div style={{ ...VALUE, color: 'var(--warning)' }}><bdi dir="auto" lang="und">{t.message}</bdi></div>
        </>)}

        <div style={LABEL}><LocalizedText source="Hash" /></div>
        <div style={MONO}><bdi dir="ltr" lang="und">{t.hash}</bdi></div>

        {/* Trackers */}
        {trackersLoading && (
          <Section title={<LocalizedText source="Trackers" />}>
            <LoadingBlock />
          </Section>
        )}
        {trackersError && (
          <Section title={<LocalizedText source="Trackers" />}>
            <Notice><LocalizedText source="Tracker details unavailable." /></Notice>
          </Section>
        )}
        {trackers && (
          <Section title={<LocalizedText source="Trackers" />}>
            <div style={{ display: 'flex', gap: 6, marginBottom: 10 }}>
              <input
                aria-label={translateInterface("New tracker URL")}
                value={newTracker}
                onChange={e => setNewTracker(e.target.value)}
                disabled={busy}
                placeholder="udp://tracker.example/announce"
                style={{
                  flex: 1, minWidth: 0, background: 'var(--surface)',
                  border: '1px solid var(--border-strong)', borderRadius: 4, color: 'var(--text)',
                  padding: '5px 7px', fontSize: 11, fontFamily: 'monospace',
                }}
              {...interfaceTextProps("New tracker URL")} />
              <button
                type="button"
                onClick={addTracker}
                disabled={busy || !newTracker.trim()}
                style={{
                  background: 'var(--accent-soft)', border: '1px solid var(--accent)', borderRadius: 4,
                  color: 'var(--accent-text)', padding: '3px 9px', fontSize: 11,
                  cursor: busy || !newTracker.trim() ? 'not-allowed' : 'pointer',
                  opacity: busy || !newTracker.trim() ? 0.5 : 1,
                }}
              >
                <LocalizedText source="Add" />
              </button>
            </div>
            {trackers.map((tr, i) => {
              const ok = !tr.message
              return (
              <div key={i} className="tng-detail-row" data-tone={ok ? 'ok' : 'warn'} style={{
                marginBottom: 8, border: '1px solid var(--border)', borderRadius: 6,
                padding: 8, background: ok ? 'var(--surface)' : 'color-mix(in srgb, var(--warning) 8%, var(--surface))',
              }}>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                  <span aria-hidden="true" style={{
                    width: 7, height: 7, borderRadius: '50%', flexShrink: 0,
                    background: ok ? 'var(--success)' : 'var(--warning)',
                  }} />
                  <div style={{
                    flex: 1, minWidth: 0, fontSize: 11, color: 'var(--muted)',
                  }}><TrackerUrl url={tr.url} /></div>
                  <button
                    type="button"
                    onClick={() => removeTracker(tr.url)}
                    disabled={busy}
                    style={{
                      background: 'none', border: '1px solid var(--border-strong)', borderRadius: 4,
                      color: 'var(--faint)', padding: '1px 6px', fontSize: 10,
                      cursor: busy ? 'not-allowed' : 'pointer', opacity: busy ? 0.5 : 1,
                    }}
                  >
                    <LocalizedText source="Remove" />
                  </button>
                </div>
                <div style={{ fontSize: 10, color: 'var(--faint)', marginTop: 1 }}>
                  <LocalizedText
                    source="Tracker scrape: {seeds} seeds, {peers} peers"
                    parameters={{
                      seeds: tr.scrape_complete.toLocaleString(getRegionalLocale()),
                      peers: tr.scrape_incomplete.toLocaleString(getRegionalLocale()),
                    }}
                  />
                  {tr.message ? <> · <bdi dir="auto" lang="und">{tr.message}</bdi></> : ''}
                </div>
              </div>
              )
            })}
            {trackers.length === 0 && (
              <EmptyBlock><LocalizedText source="No trackers configured." /></EmptyBlock>
            )}
          </Section>
        )}

        {/* Files */}
        {filesLoading && (
          <Section title={<LocalizedText source="Files" />}>
            <LoadingBlock />
          </Section>
        )}
        {filesError && (
          <Section title={<LocalizedText source="Files" />}>
            <Notice><LocalizedText source="File details unavailable." /></Notice>
          </Section>
        )}
        {files && files.length > 0 && (
          <Section title={<LocalizedText source="Files ({count})" parameters={{ count: formatRegionalNumber(files.length) }} />}>
            {files.map(f => {
              // A wanted file (priority !== 0) in a torrent the backend
              // already reports as fully complete can't itself be
              // incomplete - trust that over a stale/uninitialized
              // per-file chunk count (observed showing 0% for files that
              // are actually done).
              const fp = f.verified_bytes === undefined && t.complete && f.priority !== 0
                ? 100
                : f.size_chunks > 0 ? (f.completed_chunks / f.size_chunks) * 100 : 100
              const priority = f.priority === 0 ? 'Skipped' : f.priority >= 2 ? 'High' : 'Normal'
              return (
                <div key={f.index} className="tng-detail-row" data-tone={f.priority === 0 ? 'muted' : fp >= 100 ? 'ok' : 'active'} style={{
                  marginBottom: 8, border: '1px solid var(--border)', borderRadius: 6,
                  background: 'var(--surface)', padding: 7,
                }}>
                  <div style={{
                    fontSize: 11, color: 'var(--muted)', overflow: 'hidden',
                    textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  }} title={f.path} dir="ltr" lang="und"><bdi dir="ltr" lang="und">{f.path.split('/').pop()}</bdi></div>
                  <div style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 2 }}>
                    {f.progress_unknown ? <span style={{ flex: 1 }}><LocalizedText source="Unknown" /></span> :
                    <div role="progressbar" aria-label={translateInterface('Progress for {path}', { path: `\u2068${f.path}\u2069` })} {...interfaceTextProps('Progress for {path}')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.min(100, Math.max(0, fp))} style={{ flex: 1, height: 2, background: 'var(--surface-2)', borderRadius: 1, overflow: 'hidden' }}>
                      <div style={{ width: `${fp}%`, height: '100%', background: fp >= 100 ? 'var(--success)' : 'var(--accent)' }} />
                    </div>}
                    <span style={{ fontSize: 10, color: 'var(--faint)', flexShrink: 0 }}>{fmtSize(f.size_bytes)}</span>
                    <span style={{ fontSize: 10, color: f.priority === 0 ? 'var(--faint)' : f.priority >= 2 ? 'var(--accent)' : 'var(--success)', flexShrink: 0 }}><LocalizedText source={priority} /></span>
                  </div>
                </div>
              )
            })}
          </Section>
        )}
        {files && files.length === 0 && (
          <Section title={<LocalizedText source="Files" />}>
            <EmptyBlock><LocalizedText source="No file list available yet." /></EmptyBlock>
          </Section>
        )}

        <div style={{ height: 14 }} />
      </div>
    </aside>
  )
}

function Pill({ color, children }: { color: string; children: React.ReactNode }) {
  return (
    <span style={{
      display: 'inline-flex', alignItems: 'center', minHeight: 18,
      border: `1px solid color-mix(in srgb, ${color} 42%, transparent)`,
      background: `color-mix(in srgb, ${color} 12%, transparent)`,
      color,
      borderRadius: 999,
      padding: '0 7px',
      fontSize: 10,
      fontWeight: 700,
      whiteSpace: 'nowrap',
    }}>{children}</span>
  )
}

function Section({ title, children }: { title: React.ReactNode; children: React.ReactNode }) {
  return (
    <div style={{ marginTop: 16 }}>
      <h3 style={{
        fontSize: 10, fontWeight: 600, letterSpacing: '0.06em', textTransform: 'uppercase',
        color: 'var(--accent)', borderBottom: '1px solid var(--border)', paddingBottom: 4, margin: 0, marginBottom: 8,
      }}>{title}</h3>
      {children}
    </div>
  )
}

function LoadingBlock() {
  return (
    <div style={{
      border: '1px solid var(--border)', borderRadius: 6, background: 'var(--surface)',
      padding: 9, display: 'grid', gap: 7,
    }}>
      <span className="tng-skeleton" style={{ width: '58%', height: 10 }} />
      <span className="tng-skeleton" style={{ width: '82%', height: 8 }} />
    </div>
  )
}

function EmptyBlock({ children }: { children: React.ReactNode }) {
  return (
    <div style={{
      border: '1px dashed var(--border-strong)', borderRadius: 6,
      background: 'color-mix(in srgb, var(--surface) 70%, transparent)',
      color: 'var(--faint)', fontSize: 11, padding: '9px 10px', marginBottom: 8,
    }}>{children}</div>
  )
}

function Notice({ children }: { children: React.ReactNode }) {
  return (
    <div role="alert" aria-live="assertive" style={{
      border: '1px solid color-mix(in srgb, var(--danger) 45%, var(--border))',
      borderRadius: 6,
      background: 'color-mix(in srgb, var(--danger) 9%, var(--surface))',
      color: 'var(--danger)',
      fontSize: 11,
      padding: '8px 9px',
      marginBottom: 8,
      overflowWrap: 'anywhere',
    }}>{children}</div>
  )
}
