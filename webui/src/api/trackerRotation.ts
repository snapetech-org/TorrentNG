import { appBasePath, AuthError } from './client'

interface Selection { hash: string; tier: number; trackers: number }
export interface Review { site: string; port: number; selection: Selection[]; receipt: string }
export interface Outcome { applied: string[]; inspect?: string }
interface Change { from: string; to: string; hashes: string[] }

// Keep announce URLs out of query keys, mutation caches, redirects, messages
// and browser storage. Only render response fields checked against the request.
export async function rotateTrackers(change: Change, confirm?: string): Promise<Review | Outcome> {
  const host = new URL(change.from)
  const replacement = new URL(change.to)
  const unique = [...new Set(change.hashes.map(h => h.toLowerCase()))].sort()
  const invalid = () => new Error('Invalid tracker change')
  if (!unique.length || unique.length > 256 || unique.length !== change.hashes.length ||
    !unique.every(h => /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(h)) ||
    change.from === change.to || host.origin !== replacement.origin ||
    [host, replacement].some(u => u.protocol !== 'https:' || u.username || u.password || u.hash || u.pathname === '/')) throw invalid()

  const response = await fetch(appBasePath + '/api/v1/private-trackers/rotate', {
    method: 'POST', credentials: 'same-origin', mode: 'same-origin', redirect: 'error', cache: 'no-store',
    headers: { 'Content-Type': 'application/json', 'X-TNG-CSRF': '1' },
    body: JSON.stringify({ hashes: unique, from: change.from, to: change.to, confirm }),
  })
  if (response.status === 401) throw new AuthError()
  if (!response.ok && !(confirm && response.status === 409)) throw invalid()
  const data = await response.json()
  if (confirm) {
    const applied: string[] = data?.applied
    if (!Array.isArray(applied) || applied.some((h, i) => h !== unique[i])) throw invalid()
    if (response.ok && applied.length === unique.length) return { applied }
    if (response.status === 409 && applied.length < unique.length && data.inspect === unique[applied.length]) {
      return { applied, inspect: data.inspect }
    }
    throw invalid()
  }
  if (data?.site !== host.hostname || data.port !== Number(host.port || 443) ||
    typeof data.receipt !== 'string' || !/^[A-Za-z0-9_-]{43}$/.test(data.receipt) ||
    !Array.isArray(data.selection) || data.selection.length !== unique.length ||
    !data.selection.every((row: Selection, i: number) => row?.hash === unique[i] &&
      Number.isSafeInteger(row.tier) && row.tier >= 0 && Number.isSafeInteger(row.trackers) && row.trackers > 0)) throw invalid()
  return { site: data.site, port: data.port, selection: data.selection, receipt: data.receipt }
}
