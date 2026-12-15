import type { TorrentFile } from '../api/client'

/** A skipped file may still have verified bytes from shared boundary pieces. */
export function selectionProgress(files?: ReadonlyArray<Pick<TorrentFile, 'size_bytes' | 'verified_bytes' | 'priority'>>) {
  if (!files?.some(file => file.priority === 0)) return undefined
  let wanted = 0, done = 0, total = 0, verified = 0
  let known = true
  for (const file of files) {
    total += file.size_bytes
    if (file.verified_bytes == null && file.size_bytes > 0) known = false
    const bytes = Math.min(file.size_bytes, Math.max(0, file.verified_bytes ?? 0))
    verified += bytes
    if (file.priority !== 0) {
      wanted += file.size_bytes
      done += bytes
    }
  }
  return { wanted, total, done: known ? done : null, verified: known ? verified : null }
}
