import type { StorageRoot, TorrentSummary } from '../api/client'

export interface Diagnostic {
  state: string
  is_private: boolean
  tracker_errors: number
  tracker_warnings: number
  bytes_left: number
  active_jobs: number
  reasons: string[]
  next_actions: string[]
}
export interface TimelineEvent {
  id: number
  timestamp: number
  kind: string
  payload?: {from?: string; to?: string; amount_left?: number}
}
type Rate = {download_limit: number | null}
type Evidence = {
  item: Pick<TorrentSummary, 'complete' | 'finalizing' | 'peers_connected' | 'down_rate'>
  report?: Diagnostic
  root?: Pick<StorageRoot, 'ok' | 'readonly' | 'available_bytes'>
  trackers?: number
  local?: Rate
  global?: Rate & {speed_limits_mode: boolean}
}
export function configuredCap({local, global}: Pick<Evidence, 'local' | 'global'>) {
  const individual = local?.download_limit ?? 0
  const shared = global?.speed_limits_mode ? global.download_limit ?? 0 : 0
  const positive = [individual, shared].filter(n => n > 0)
  if (!positive.length) return undefined
  return {bytes: Math.min(...positive), shared: shared > 0 && (!individual || shared <= individual)}
}

export function advice(e: Evidence) {
  const {report: d, item, root} = e
  const cap = configuredCap(e)
  if (item.finalizing) return 'The data is waiting for a disk confirmation. Leave the download folder connected.'
  if (!d) return 'The engine has not confirmed the current state. Check again before changing anything.'
  if (d.state === 'checking') return 'Checking the existing files. Wait for verification to finish before moving or restarting.'
  if (d.state === 'seeding' && d.bytes_left === 0) return 'The selected download is complete. Upload activity depends on requests from other peers.'
  if (root && !root.ok) return 'The download folder is unavailable. Reconnect the original drive before resuming.'
  if (d.bytes_left > 0 && root?.readonly) return 'This download needs a writable folder. Check the mount and permissions before resuming.'
  if (d.bytes_left > 0 && root?.available_bytes === 0) return 'The destination reports no free space. Check available storage before resuming.'
  if (d.active_jobs > 0) return 'A job is working on this torrent. Check its progress before repeating an operation.'
  if (d.state === 'paused' || d.state === 'stopped') return 'This torrent is paused. Check the file selection and use Start when ready.'
  if (d.state === 'queued') return 'Waiting for a download slot. Check the queue order and the number of active downloads.'
  if (d.state === 'error') return 'The engine reported an error. Check storage and tracker messages before retrying.'
  if (item.down_rate > 0 && cap && item.down_rate >= cap.bytes * 0.9) return 'The current speed is near a configured limit. Check speed settings if you expected a faster download.'
  if (item.down_rate > 0) return 'Data is arriving. No current download stall is evident.'
  if (d.is_private && e.trackers === 0) return 'This private torrent has no tracker. Restore the tracker supplied by its site.'
  if (d.tracker_errors > 0 && item.peers_connected === 0) return 'A tracker reported an error and there are no connected peers. Check the tracker response before reannouncing.'
  if (d.state === 'metadata_pending') return 'Waiting for a peer with the file list. You can also use the original torrent file.'
  if (!item.complete && item.peers_connected === 0) return 'No peers are connected. Check tracker availability and incoming connections. The swarm may be quiet.'
  return 'The available data does not explain the wait. Check again after the next tracker update.'
}

// Use explicit event semantics, never infer a cause from mere proximity in time.
export function explainEvent(event: TimelineEvent) {
  if (event.kind === 'torrent_state_changed') {
    if (event.payload?.to === 'seeding' && event.payload.amount_left === 0) return 'The selected data finished downloading. Seeding began.'
    if (event.payload?.from === 'seeding' && event.payload?.to === 'downloading' && (event.payload?.amount_left ?? 0) > 0)
      return 'The torrent needs more data and has returned to downloading.'
    if (event.payload?.to === 'paused') return 'Paused. The state change alone does not identify who paused it.'
    return 'State changed. No cause was recorded in this event.'
  }
  switch (event.kind) {
    case 'recheck_recovered_paused': return 'An interrupted check was recovered. The torrent stayed paused.'
    case 'check_requested': return 'File verification requested.'
    case 'limits_updated': return 'Transfer limits changed. Review the current speed and seeding rules.'
    case 'tracker_reannounce_requested': return 'A tracker refresh was requested. Its result may still be pending.'
    case 'metadata_resolved': return 'The file list became available.'
    case 'torrent_remove_queued': return 'Removal queued. Check the storage job for its final result.'
    case 'torrent_remove_failed': return 'Removal failed. Check which files remain before retrying.'
    default: return undefined
  }
}
