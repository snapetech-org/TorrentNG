import type { TorrentFile } from '../api/client'

type File = Pick<
  TorrentFile,
  'path' | 'size_bytes' | 'index' | 'priority' | 'verified_bytes'
>
const media =
  /\.(?:mp4|mkv|avi|webm|m4[abv]|flac|mp3|epub|cb[rz]|pdf|ogg|opus|mov)$/i
export function rankFiles(files: File[], rate: number, minutes: number) {
  return files
    .filter(
      (f) =>
        f.priority === 1 &&
        media.test(f.path) &&
        f.size_bytes > 0 &&
        f.verified_bytes != null &&
        f.verified_bytes >= 0 &&
        f.verified_bytes < f.size_bytes,
    )
    .map((f) => {
      const remaining = f.size_bytes - (f.verified_bytes ?? 0)
      const seconds = rate > 0 ? Math.ceil(remaining / rate) : null
      const fits = seconds === null ? null : seconds <= 60 * minutes
      return { f, remaining, seconds, fits }
    })
    .sort(
      (a, b) =>
        Number(b.fits) - Number(a.fits) ||
        a.f.path.localeCompare(b.f.path, undefined, { numeric: true }) ||
        a.remaining - b.remaining,
    )
}
export function stillEligible(before: File, after: File[]) {
  return after.some(
    (f) =>
      f.index === before.index &&
      f.path === before.path &&
      f.size_bytes === before.size_bytes &&
      f.priority === 1 &&
      f.verified_bytes != null &&
      f.verified_bytes >= 0 &&
      f.verified_bytes < f.size_bytes,
  )
}
