// Keep IDs and outcomes across reloads in this tab. Paths, tokens, hashes and
// server errors stay off disk. A late reply cannot re-create a dismissed job.
type Operation = 'move' | 'import' | 'delete'
type Outcome = 'pending' | 'unknown' | 'failed' | 'cancelled' | 'completed'
interface Receipt { id: string; action: Operation; state: Outcome; at: number }
const key = 'torrentng.storage-jobs.' + (window.__TNG_BASE_PATH__ ?? '').replace(/\/+$/, '')
const valid = (id: unknown): id is string => typeof id === 'string' && /^[a-z0-9_-]{1,256}$/i.test(id)
const final = (state: string) => ['failed', 'cancelled', 'completed'].includes(state)
export const unsettled = (r: Receipt) => !final(r.state)
function restore(): Receipt[] {
  try {
    const value = JSON.parse(sessionStorage.getItem(key) ?? '[]')
    if (Array.isArray(value)) return value.filter(r => valid(r?.id) && ['move','import','delete'].includes(r.action) &&
      ['pending','unknown','failed','cancelled','completed'].includes(r.state) && Number.isFinite(r.at) &&
      r.at > Date.now() - 86400000 && r.at <= Date.now()).slice(0, 1024)
  } catch { /* private browsing may disable storage */ }
  return []
}
let rows = restore()
const listeners = new Set<() => void>()
export const receipts = () => rows
export function observeReceipts(notify: () => void) {
  listeners.add(notify)
  return () => { listeners.delete(notify) }
}
function commit(next: Receipt[]) {
  rows = next
  try {
    if (rows.length) sessionStorage.setItem(key, JSON.stringify(rows))
    else sessionStorage.removeItem(key)
  } catch { /* keep following work in memory */ }
  listeners.forEach(fn => fn())
}
export function expireReceipts() {
  const current = rows.filter(r => r.at > Date.now() - 86400000)
  if (current.length !== rows.length) commit(current)
}
export function recordJobs(ids: string[], action: Operation) {
  const seen = new Set(ids.filter(valid))
  if (seen.size) {
    const at = Date.now()
    const added: Receipt[] = [...seen].map(id => ({ id, action, at, state: 'pending' }))
    const all = [...added, ...rows.filter(r => !seen.has(r.id))]
    commit([...all.filter(unsettled), ...all.filter(r => !unsettled(r))].slice(0, 1024))
  }
  if (ids.some(id => !valid(id))) throw new Error('Invalid storage job receipt. Check Jobs before retrying.')
}
export function recordOutcome(id: string, state: string) {
  const next: Outcome = final(state) ? state as Outcome : state === 'unknown' ? 'unknown' : 'pending'
  if (rows.some(r => r.id === id && unsettled(r) && r.state !== next)) {
    commit(rows.map(r => r.id === id ? {...r, state: next} : r))
  }
}
export function forgetReceipt(id?: string) {
  commit(id ? rows.filter(r => r.id !== id) : [])
}
