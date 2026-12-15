import { SwarmSwitchPanel } from './SwarmSwitchPanel'
import { LocalizedErrorText, LocalizedText } from '../lib/LocalizedText'
import { useInterfaceLanguage } from '../lib/interfaceLocale'
import { formatRegionalNumber } from '../lib/localeFormat'
import { useEffect, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api, type TorrentSummary, type TorrentFile, type Tracker } from '../api/client'
import { TrackerUrl } from '../lib/maskUrl'
import { useDialogFocus } from '../hooks/useDialogFocus'

type Tab = 'general' | 'trackers' | 'files' | 'limits' | 'swarm'

interface Props {
  torrent: TorrentSummary
  onClose: () => void
}

const INPUT: React.CSSProperties = {
  width: '100%', background: 'var(--bg)', border: '1px solid var(--border-strong)', borderRadius: 5,
  color: 'var(--text)', padding: '6px 8px', fontSize: 12, outline: 'none', boxSizing: 'border-box',
}

export function TorrentPropertiesDialog({ torrent, onClose }: Props) {
  const qc = useQueryClient()
  const { t, textProps } = useInterfaceLanguage()
  const [tab, setTab] = useState<Tab>('general')
  const [name, setName] = useState(torrent.name)
  const [location, setLocation] = useState(torrent.directory)
  const [category, setCategory] = useState(torrent.category)
  const [tagsText, setTagsText] = useState(torrent.tags)
  const [ratioLimit, setRatioLimit] = useState<string>()
  const [activeMinutes, setActiveMinutes] = useState<string>()
  const [seedMinutes, setSeedMinutes] = useState<string>()
  const { data: limits } = useQuery({
    queryKey: ['torrent-limits', torrent.hash],
    queryFn: () => api.torrents.limits(torrent.hash),
    enabled: tab === 'limits',
    retry: false,
  })
  const [newTracker, setNewTracker] = useState('')
  const [editingTracker, setEditingTracker] = useState<Tracker | null>(null)
  const [trackerUrl, setTrackerUrl] = useState('')
  const [renamingFile, setRenamingFile] = useState<TorrentFile | null>(null)
  const [fileName, setFileName] = useState('')
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState<{ source: string } | { raw: string } | null>(null)
  const [messageTone, setMessageTone] = useState<'ok' | 'error'>('ok')
  const dialogRef = useDialogFocus(onClose)

  const { data: categories = [] } = useQuery({ queryKey: ['categories'], queryFn: api.categories.list })
  const { data: allTags = [] } = useQuery({ queryKey: ['tags'], queryFn: api.tags.list })
  const { data: trackers = [], isLoading: trackersLoading, error: trackersError } = useQuery({
    queryKey: ['trackers', torrent.hash],
    queryFn: () => api.torrents.trackers(torrent.hash),
    staleTime: 2_000,
    refetchInterval: 5_000,
  })
  const { data: files = [], isLoading: filesLoading, error: filesError } = useQuery({
    queryKey: ['files', torrent.hash],
    queryFn: () => api.torrents.files(torrent.hash),
    staleTime: 2_000,
    refetchInterval: 5_000,
  })

  useEffect(() => {
    if (editingTracker) setTrackerUrl(editingTracker.url)
  }, [editingTracker])

  async function apply(label: string, fn: () => Promise<void>) {
    setBusy(true)
    setMessage(null)
    setMessageTone('ok')
    try {
      await fn()
      setMessage({ source: label })
      qc.invalidateQueries({ queryKey: ['torrents'], exact: false })
      qc.invalidateQueries({ queryKey: ['trackers', torrent.hash] })
      qc.invalidateQueries({ queryKey: ['files', torrent.hash] })
      qc.invalidateQueries({ queryKey: ['torrent-limits', torrent.hash] })
      qc.invalidateQueries({ queryKey: ['tags'] })
      qc.invalidateQueries({ queryKey: ['categories'] })
    } catch (err) {
      setMessage({ raw: err instanceof Error ? err.message : String(err) })
      setMessageTone('error')
    } finally {
      setBusy(false)
    }
  }

  const tags = tagsText.split(',').map(t => t.trim()).filter(Boolean)

  return (
    <div style={{
      position: 'fixed', inset: 0, background: 'rgba(2,6,23,0.72)', zIndex: 1200,
      display: 'grid', placeItems: 'center', padding: 22,
    }} onClick={e => { if (!busy && e.target === e.currentTarget) onClose() }}>
      <div ref={dialogRef} role="dialog" aria-modal="true" aria-labelledby="torrent-properties-title" aria-describedby="torrent-properties-description" tabIndex={-1} className="tng-properties-dialog tng-modal" style={{
        width: 'min(820px, 100%)', height: 'min(680px, 90vh)', background: 'var(--panel)',
        border: '1px solid var(--border-strong)', borderRadius: 8, display: 'flex', flexDirection: 'column',
        boxShadow: '0 24px 60px var(--shadow)',
      }} onClick={e => e.stopPropagation()}>
        <header style={{ padding: '12px 14px', borderBottom: '1px solid var(--border)', display: 'flex', gap: 12 }}>
          <div style={{ flex: 1, minWidth: 0 }}>
            <h2 id="torrent-properties-title" style={{ margin: 0, color: 'var(--text)', fontWeight: 700, fontSize: 15 }}><LocalizedText source="Properties" /></h2>
            <div id="torrent-properties-description" style={{ color: 'var(--faint)', fontSize: 12, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{torrent.name}</div>
          </div>
          {busy && <span role="status" aria-live="polite" style={{
            alignSelf: 'center', color: 'var(--accent-text)', background: 'var(--accent-soft)', border: '1px solid var(--accent)',
            borderRadius: 999, padding: '2px 8px', fontSize: 11, fontWeight: 700,
          }}><LocalizedText source="Saving" /></span>}
          <button type="button" onClick={onClose} disabled={busy} style={smallButton('var(--muted)', busy)}><LocalizedText source="Close" /></button>
        </header>

        <div className="tng-properties-body" style={{ display: 'flex', minHeight: 0, flex: 1 }}>
          <nav className="tng-properties-tabs" role="tablist" aria-label={t("Torrent property sections")} style={{ width: 150, borderRight: '1px solid var(--border)', padding: 10 }} {...textProps("Torrent property sections")}>
            {(['general', 'trackers', 'files', 'limits', 'swarm'] as Tab[]).map(item => (
              <button
                key={item}
                id={`torrent-properties-tab-${item}`}
                type="button"
                role="tab"
                aria-selected={tab === item}
                aria-controls={`torrent-properties-panel-${item}`}
                tabIndex={tab === item ? 0 : -1}
                onKeyDown={event => {
                  const tabs: Tab[] = ['general', 'trackers', 'files', 'limits', 'swarm']
                  const currentIndex = tabs.indexOf(item)
                  const nextIndex = event.key === 'ArrowDown' || event.key === 'ArrowRight'
                    ? (currentIndex + 1) % tabs.length
                    : event.key === 'ArrowUp' || event.key === 'ArrowLeft'
                      ? (currentIndex - 1 + tabs.length) % tabs.length
                      : event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : -1
                  if (nextIndex < 0) return
                  event.preventDefault()
                  const next = tabs[nextIndex]
                  setTab(next)
                  window.setTimeout(() => document.getElementById(`torrent-properties-tab-${next}`)?.focus(), 0)
                }}
                onClick={() => setTab(item)}
                disabled={busy}
                style={{
                width: '100%', textAlign: 'left', marginBottom: 5, borderRadius: 5,
                background: tab === item ? 'var(--accent-soft)' : 'transparent',
                border: '1px solid ' + (tab === item ? 'var(--accent)' : 'transparent'),
                color: tab === item ? 'var(--accent-text)' : 'var(--muted)',
                padding: '7px 9px', fontSize: 12, cursor: busy ? 'not-allowed' : 'pointer',
                textTransform: 'capitalize', opacity: busy && tab !== item ? 0.55 : 1,
                display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8,
              }}>
                <span><LocalizedText source={item[0].toUpperCase() + item.slice(1)} /></span>
                {item === 'trackers' && trackers.length > 0 && <TabCount>{trackers.length}</TabCount>}
                {item === 'files' && files.length > 0 && <TabCount>{files.length}</TabCount>}
              </button>
            ))}
          </nav>

          <main className="tng-properties-main" role="tabpanel" id={`torrent-properties-panel-${tab}`} aria-labelledby={`torrent-properties-tab-${tab}`} tabIndex={0} style={{ flex: 1, overflowY: 'auto', padding: 14 }}>
            {tab === 'swarm' && <SwarmSwitchPanel key={torrent.hash} hash={torrent.hash} showUnsupported onRemoved={onClose} />}
            {tab === 'general' && (
              <div style={{ display: 'grid', gap: 12 }}>
                <Field label="Name">
                  <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 8 }}>
                    <input aria-label={t("Torrent name")} value={name} onChange={e => setName(e.target.value)} disabled={busy} style={INPUT} {...textProps("Torrent name")} />
                    <button type="button" disabled={busy || !name.trim()} onClick={() => apply('Renamed', () => api.torrents.rename(torrent.hash, name.trim()))} style={smallButton('#93c5fd', busy || !name.trim())}><LocalizedText source="Rename" /></button>
                  </div>
                </Field>
                <Field label="Location">
                  <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 8 }}>
                    <input aria-label={t("Save location")} value={location} onChange={e => setLocation(e.target.value)} disabled={busy} style={{ ...INPUT, fontFamily: 'monospace' }} {...textProps("Save location")} />
                    <button type="button" disabled={busy || !location.trim()} onClick={() => apply('Location updated', () => api.torrents.setLocation([torrent.hash], location.trim()))} style={smallButton('#93c5fd', busy || !location.trim())}><LocalizedText source="Move" /></button>
                  </div>
                </Field>
                <Field label="Category">
                  <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 8 }}>
                    <select aria-label={t("Category")} {...textProps("Category")} value={category} onChange={e => setCategory(e.target.value)} disabled={busy} style={INPUT}>
                      <option value="" {...textProps("None")}>{t("None")}</option>
                      {categories.map(c => <option key={c.name} value={c.name}>{c.name}</option>)}
                    </select>
                    <button type="button" disabled={busy} onClick={() => apply('Category updated', () => api.torrents.setCategory(torrent.hash, category))} style={smallButton('#93c5fd', busy)}><LocalizedText source="Apply" /></button>
                  </div>
                </Field>
                <Field label="Tags">
                  <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 8 }}>
                    <input aria-label={t("Tags")} {...textProps("Tags")} value={tagsText} onChange={e => setTagsText(e.target.value)} disabled={busy} placeholder={t('Comma-separated tags')} style={INPUT} {...textProps('Comma-separated tags')} />
                    <button type="button" disabled={busy} onClick={() => apply('Tags updated', () => api.torrents.setTags([torrent.hash], tags))} style={smallButton('#93c5fd', busy)}><LocalizedText source="Apply" /></button>
                  </div>
                  {allTags.length > 0 && (
                    <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', marginTop: 7 }}>
                      {allTags.map(tag => (
                        <button
                          type="button"
                          key={tag}
                          className="tng-tag-chip"
                          data-active={tags.includes(tag) ? 'true' : 'false'}
                          disabled={busy}
                          onClick={() => setTagsText(Array.from(new Set([...tags, tag])).join(','))}
                          style={{ ...chipButton, opacity: busy ? 0.55 : 1, cursor: busy ? 'not-allowed' : 'pointer' }}
                        >{tag}</button>
                      ))}
                    </div>
                  )}
                </Field>
                <div className="tng-two-col" style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10, color: 'var(--muted)', fontSize: 12 }}>
                  <Info label="Hash" value={torrent.hash} mono />
                  <div className="tng-metric-tile" style={{ border: '1px solid var(--border)', borderRadius: 7, background: 'var(--surface)', padding: 9 }}>
                        <div style={{ color: 'var(--faint)', fontSize: 10, textTransform: 'uppercase', marginBottom: 3 }}><LocalizedText source="Tracker" /></div>
                    <div style={{ overflowWrap: 'anywhere' }}>{torrent.tracker_url ? <TrackerUrl url={torrent.tracker_url} /> : '-'}</div>
                  </div>
                  <Info label={t("Save path")} value={torrent.directory || '-'} mono />
                  <Info label="Message" value={torrent.message || '-'} />
                </div>
              </div>
            )}

            {tab === 'trackers' && (
              <div>
                <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 8, marginBottom: 12 }}>
                  <input aria-label={t("New tracker URL")} value={newTracker} onChange={e => setNewTracker(e.target.value)} disabled={busy} placeholder="udp://tracker.example/announce" style={{ ...INPUT, fontFamily: 'monospace' }} {...textProps("New tracker URL")} />
                  <button type="button" disabled={busy || !newTracker.trim()} onClick={() => apply('Tracker added', async () => {
                    await api.torrents.patchTrackers(torrent.hash, { add: [newTracker.trim()] })
                    setNewTracker('')
                  })} style={smallButton('#93c5fd', busy || !newTracker.trim())}><LocalizedText source="Add" /></button>
                </div>
                {trackersLoading && <LoadingRows count={2} />}
                {trackersError && <Notice><LocalizedText source="Tracker details unavailable." /></Notice>}
                {!trackersLoading && !trackersError && trackers.length === 0 && (
                  <EmptyState><LocalizedText source="No trackers configured." /></EmptyState>
                )}
                {trackers.map(tracker => (
                  <div
                    key={tracker.url}
                    className="tng-properties-row"
                    data-tone={tracker.message ? 'warn' : 'ok'}
                    style={{
                      border: '1px solid var(--border)', borderRadius: 7, padding: 9,
                      marginBottom: 7, background: tracker.message ? 'color-mix(in srgb, var(--warning) 7%, var(--surface))' : 'var(--surface)',
                    }}
                  >
                    {editingTracker?.url === tracker.url ? (
                      <div className="tng-action-grid-3" style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: 7 }}>
                        <input aria-label={t("Tracker URL")} value={trackerUrl} onChange={e => setTrackerUrl(e.target.value)} disabled={busy} style={{ ...INPUT, fontFamily: 'monospace' }} {...textProps("Tracker URL")} />
                        <button type="button" disabled={busy || !trackerUrl.trim()} onClick={() => apply('Tracker edited', async () => {
                          await api.torrents.patchTrackers(torrent.hash, { edit: [{ orig_url: tracker.url, new_url: trackerUrl.trim() }] })
                          setEditingTracker(null)
                        })} style={smallButton('#93c5fd', busy || !trackerUrl.trim())}><LocalizedText source="Save" /></button>
                        <button type="button" disabled={busy} onClick={() => setEditingTracker(null)} style={smallButton('var(--muted)', busy)}><LocalizedText source="Cancel" /></button>
                      </div>
                    ) : (
                      <div className="tng-action-grid-3" style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: 7, alignItems: 'center' }}>
                        <div>
                          <div style={{ color: 'var(--text)', fontSize: 11, overflowWrap: 'anywhere' }}><TrackerUrl url={tracker.url} /></div>
                          <div style={{ color: 'var(--faint)', fontSize: 11 }}>
                            <LocalizedText
                              source="Tracker scrape: {seeds} seeds, {peers} peers"
                              parameters={{
                                seeds: formatRegionalNumber(tracker.scrape_complete),
                                peers: formatRegionalNumber(tracker.scrape_incomplete),
                              }}
                            />
                            {tracker.message ? <> — <bdi dir="auto" lang="und">{tracker.message}</bdi></> : ''}
                          </div>
                        </div>
                        <button type="button" disabled={busy} onClick={() => setEditingTracker(tracker)} style={smallButton('var(--muted)', busy)}><LocalizedText source="Edit" /></button>
                        <button type="button" disabled={busy} onClick={() => apply('Tracker removed', () => api.torrents.patchTrackers(torrent.hash, { remove: [tracker.url] }))} style={smallButton('#f87171', busy)}><LocalizedText source="Remove" /></button>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            )}

            {tab === 'files' && (
              <div style={{ display: 'grid', gap: 7 }}>
                {filesLoading && <LoadingRows count={3} />}
                {filesError && <Notice><LocalizedText source="File details unavailable." /></Notice>}
                {!filesLoading && !filesError && files.length === 0 && (
                  <EmptyState><LocalizedText source="No files reported." /></EmptyState>
                )}
                {files.map(file => <FileRow
                  key={file.index}
                  file={file}
                  torrentComplete={torrent.complete}
                  busy={busy}
                  renaming={renamingFile?.index === file.index}
                  name={fileName}
                  onName={setFileName}
                  onRenameStart={() => {
                    setRenamingFile(file)
                    setFileName(file.path.split('/').pop() || file.path)
                  }}
                  onRenameCancel={() => setRenamingFile(null)}
                  onRenameSave={() => apply('File renamed', async () => {
                    await api.torrents.renameFile(torrent.hash, file.index, fileName.trim())
                    setRenamingFile(null)
                  })}
                  onPriority={(priority) => apply('File priority updated', () => api.torrents.setFilePriority(torrent.hash, [file.index], priority))}
                />)}
              </div>
            )}

            {tab === 'limits' && (
              <div style={{ display: 'grid', gap: 12, maxWidth: 420 }}>
                <Field label={t("Ratio limit")}>
                  <input aria-label={t("Ratio limit")} value={ratioLimit ?? limits?.seed_ratio_limit ?? ''} onChange={e => setRatioLimit(e.target.value)} disabled={busy} placeholder={t("Blank keeps current, -1 clears")} style={INPUT} {...textProps("Ratio limit")} />
                </Field>
                <Field label={t("Total seeding time in minutes")}>
                  <input aria-label={t("Total seeding time in minutes")} value={activeMinutes ?? limits?.seed_time_limit ?? ''} onChange={e => setActiveMinutes(e.target.value)} disabled={busy} placeholder={t("Blank keeps current, -1 clears")} style={INPUT} {...textProps("Total seeding time in minutes")} />
                </Field>
                <div style={{color: 'var(--muted)', fontSize: 12}}><LocalizedText source="Total time counts while seeding. Idle time resets after an upload. Use −1 for unlimited or −2 for the server default." /></div>
                <Field label={t("Idle seeding limit in minutes")}>
                  <input aria-label={t("Idle seeding limit in minutes")} value={seedMinutes ?? limits?.seed_idle_limit ?? ''} onChange={e => setSeedMinutes(e.target.value)} disabled={busy} placeholder={t("Blank keeps current, -1 clears")} style={INPUT} {...textProps("Idle seeding limit in minutes")} />
                </Field>
                <button type="button" disabled={busy} onClick={() => apply('Share limits updated', async () => {
                  await api.torrents.setShareLimits(
                    [torrent.hash],
                    ratioLimit?.trim() ? Number(ratioLimit) : undefined,
                    seedMinutes?.trim() ? Number(seedMinutes) : undefined,
                    activeMinutes?.trim() ? Number(activeMinutes) : undefined,
                  )
                  setRatioLimit(undefined)
                  setSeedMinutes(undefined)
                  setActiveMinutes(undefined)
                })} style={{ ...smallButton('#93c5fd', busy), width: 'fit-content' }}><LocalizedText source="Apply share limits" /></button>
                {limits && <div role="status"><LocalizedText source={limits.sequential_download ? 'Sequential download is on' : 'Sequential download is off'} /></div>}
                <button type="button" aria-pressed={limits?.sequential_download} disabled={busy || !limits} onClick={() => apply('Sequential toggled', () => api.torrents.setSequential([torrent.hash], !limits?.sequential_download))} style={{ ...smallButton('#f59e0b', busy), color: 'var(--text)', width: 'fit-content' }}><LocalizedText source="Toggle sequential download" /></button>
              </div>
            )}
          </main>
        </div>
        {message && <div role={messageTone === 'error' ? 'alert' : 'status'} aria-live={messageTone === 'error' ? 'assertive' : 'polite'} style={{
          borderTop: '1px solid var(--border)', padding: '8px 14px',
          color: messageTone === 'error' ? 'var(--danger)' : 'var(--success)', fontSize: 12,
          background: messageTone === 'error' ? 'color-mix(in srgb, var(--danger) 8%, transparent)' : 'color-mix(in srgb, var(--success) 7%, transparent)',
          overflowWrap: 'anywhere',
        }}>{message && ('source' in message ? <LocalizedText source={message.source} /> : <LocalizedErrorText message={message.raw} />)}</div>}
      </div>
    </div>
  )
}

function FileRow({ file, torrentComplete, busy, renaming, name, onName, onRenameStart, onRenameCancel, onRenameSave, onPriority }: {
  file: TorrentFile
  torrentComplete: boolean
  busy: boolean
  renaming: boolean
  name: string
  onName: (name: string) => void
  onRenameStart: () => void
  onRenameCancel: () => void
  onRenameSave: () => void
  onPriority: (priority: number) => void
}) {
  const { t, textProps } = useInterfaceLanguage()
  // A wanted file (priority !== 0) in a torrent the backend already reports
  // as fully complete can't itself be incomplete - trust that over a
  // stale/uninitialized per-file chunk count (observed showing 0% for files
  // that are actually done).
  const pct = file.verified_bytes === undefined && torrentComplete && file.priority !== 0
    ? 100
    : file.size_chunks ? Math.round((file.completed_chunks / file.size_chunks) * 100) : 100
  const priority = file.priority === 0
    ? { label: 'Skipped', color: 'var(--faint)' }
    : file.priority >= 2
      ? { label: 'High', color: 'var(--accent)' }
      : { label: 'Normal', color: 'var(--success)' }
  return (
    <div
      className="tng-properties-row"
      data-tone={file.priority === 0 ? 'muted' : pct >= 100 ? 'ok' : 'active'}
      style={{ border: '1px solid var(--border)', borderRadius: 7, padding: 9, background: 'var(--surface)' }}
    >
      {renaming ? (
        <div className="tng-action-grid-3" style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: 7 }}>
          <input aria-label={t("File name")} value={name} onChange={e => onName(e.target.value)} style={INPUT} {...textProps("File name")} />
          <button type="button" disabled={busy || !name.trim()} onClick={onRenameSave} style={smallButton('#93c5fd', busy || !name.trim())}><LocalizedText source="Save" /></button>
          <button type="button" disabled={busy} onClick={onRenameCancel} style={smallButton('var(--muted)', busy)}><LocalizedText source="Cancel" /></button>
        </div>
      ) : (
        <div className="tng-action-grid-3" style={{ display: 'grid', gridTemplateColumns: '1fr auto auto', gap: 7, alignItems: 'center' }}>
          <div style={{ minWidth: 0 }}>
            <div style={{ color: 'var(--text)', fontSize: 12, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={file.path} dir="ltr" lang="und"><bdi dir="ltr" lang="und">{file.path}</bdi></div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 4 }}>
              <div role="progressbar" aria-label={t('File progress for {path}', { path: `\u2068${file.path}\u2069` })} {...textProps('File progress for {path}')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.min(100, Math.max(0, pct))} style={{ flex: 1, height: 4, background: 'var(--surface-2)', borderRadius: 999, overflow: 'hidden' }}>
                <div style={{
                  width: `${Math.min(100, Math.max(0, pct))}%`, height: '100%',
                  background: pct >= 100 ? 'var(--success)' : 'var(--accent)',
                }} />
              </div>
              <span style={{ color: 'var(--faint)', fontSize: 10, flexShrink: 0 }}>{pct}%</span>
              <span style={{
                color: priority.color, fontSize: 10, fontWeight: 700,
                border: '1px solid var(--border)', borderRadius: 999, padding: '0 6px',
                background: 'var(--bg)',
              }}><LocalizedText source={priority.label} /></span>
            </div>
          </div>
          <select aria-label={t('Priority for {path}', { path: `\u2068${file.path}\u2069` })} {...textProps('Priority for {path}')} value={file.priority} disabled={busy} onChange={e => onPriority(Number(e.target.value))} style={{ ...INPUT, width: 112 }}>
            <option value={0}><LocalizedText source="Do not download" /></option>
            <option value={1} {...textProps("Normal")}>{t("Normal")}</option>
            <option value={2} {...textProps("High")}>{t("High")}</option>
          </select>
          <button type="button" disabled={busy} onClick={onRenameStart} style={smallButton('var(--muted)', busy)}><LocalizedText source="Rename" /></button>
        </div>
      )}
    </div>
  )
}

function Field({ label, children }: { label: string; children: React.ReactNode }) {
  const { t, textProps } = useInterfaceLanguage()
  return <div className="tng-form-card" role="group" aria-label={t(label)} {...textProps(label)} style={{
    display: 'grid', gap: 6, color: 'var(--muted)', fontSize: 11, fontWeight: 700,
    textTransform: 'uppercase', background: 'var(--surface)', border: '1px solid var(--border)',
    borderRadius: 7, padding: 10,
  }}><span {...textProps(label)}>{t(label)}</span>{children}</div>
}

function LoadingRows({ count }: { count: number }) {
  return (
    <div style={{ display: 'grid', gap: 7 }}>
      {Array.from({ length: count }, (_, index) => (
        <div key={index} style={{
          border: '1px solid var(--border)', borderRadius: 7, background: 'var(--surface)',
          padding: '9px 10px', display: 'grid', gap: 7,
        }}>
          <span className="tng-skeleton" style={{ width: index % 2 ? '46%' : '64%', height: 10 }} />
          <span className="tng-skeleton" style={{ width: index % 2 ? '76%' : '52%', height: 8 }} />
        </div>
      ))}
    </div>
  )
}

function EmptyState({ children }: { children: React.ReactNode }) {
  return <div style={{
    color: 'var(--faint)', fontSize: 12,
    border: '1px dashed var(--border-strong)', borderRadius: 7,
    background: 'color-mix(in srgb, var(--surface) 72%, transparent)',
    padding: '12px 13px',
  }}>{children}</div>
}

function Notice({ children }: { children: React.ReactNode }) {
  return <div role="alert" aria-live="assertive" style={{
    color: 'var(--danger)', fontSize: 12,
    background: 'color-mix(in srgb, var(--danger) 9%, var(--surface))',
    border: '1px solid color-mix(in srgb, var(--danger) 45%, var(--border))',
    borderRadius: 6,
    padding: '8px 9px',
    overflowWrap: 'anywhere',
  }}>{children}</div>
}

function TabCount({ children }: { children: React.ReactNode }) {
  return (
    <span style={{
      border: '1px solid var(--border)', borderRadius: 999, padding: '0 6px',
      background: 'var(--surface)', color: 'var(--faint)', fontSize: 10,
    }}>{children}</span>
  )
}

function Info({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  const { t, textProps } = useInterfaceLanguage()
  return <div className="tng-metric-tile" style={{ border: '1px solid var(--border)', borderRadius: 7, background: 'var(--surface)', padding: 9 }}>
    <div style={{ color: 'var(--faint)', fontSize: 10, textTransform: 'uppercase', marginBottom: 3 }} {...textProps(label)}>{t(label)}</div>
    <div style={{ fontFamily: mono ? 'monospace' : undefined, overflowWrap: 'anywhere' }}>{value}</div>
  </div>
}

function smallButton(color: string, disabled = false): React.CSSProperties {
  return {
    background: 'var(--surface-2)', border: `1px solid color-mix(in srgb, ${color} 42%, var(--border))`, borderRadius: 5,
    color: `color-mix(in srgb, ${color} 78%, var(--text))`, padding: '5px 9px', fontSize: 12,
    cursor: disabled ? 'not-allowed' : 'pointer', opacity: disabled ? 0.55 : 1,
  }
}

const chipButton: React.CSSProperties = {
  background: 'var(--surface)',
  border: '1px solid var(--border-strong)',
  borderRadius: 12,
  color: 'var(--muted)',
  padding: '2px 7px',
  fontSize: 11,
  cursor: 'pointer',
}
