import { appBasePath } from '../api/client'

// Tab-scoped, expiring receipts only. No magnet links, tracker credentials,
// source files, names, or destinations. Storage may be disabled by the user.
const key = 'torrentng.pending-review.' + appBasePath
const valid = (s: unknown): s is string => typeof s === 'string' && /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i.test(s)
export function pendingReviews(): string[] {
  try {
    const value = JSON.parse(sessionStorage.getItem(key) ?? 'null')
    if (value?.expires > Date.now() && Array.isArray(value.hashes)) return value.hashes.filter(valid).slice(-1024)
    sessionStorage.removeItem(key)
  } catch { /* review is still available in the current dialog */ }
  return []
}
export function storeReviews(hashes: string[]) {
  try {
    if (!hashes.length) sessionStorage.removeItem(key)
    else sessionStorage.setItem(key, JSON.stringify({expires: Date.now() + 86400000, hashes: [...new Set(hashes.filter(valid))].slice(-1024)}))
  } catch { /* session storage is optional */ }
}
