import { afterEach, expect, it, vi } from 'vitest'
import { api } from '../api/client'
import { expireReceipts, forgetReceipt, receipts, recordJobs, recordOutcome } from './storageReceipts'
afterEach(() => { forgetReceipt(); sessionStorage.clear(); vi.unstubAllGlobals(); vi.useRealTimers() })

it('follows all accepted moves even when a different row failed', async () => {
  const stub = vi.fn().mockResolvedValueOnce(Response.json({errors: ['item 3 failed'], pending_jobs: ['job1','job2']}))
  vi.stubGlobal('fetch', stub)
  await expect(api.torrents.setLocation(['1','2','3'], '/secret')).rejects.toThrow('item 3 failed')
  expect(receipts().map(row => row.id)).toEqual(['job1','job2'])
  expect(sessionStorage.getItem('torrentng.storage-jobs.')).not.toContain('/secret')
  recordOutcome('job1', 'failed')
  recordOutcome('job1', 'running')
  expect(receipts()[0].state).toBe('failed')
})

it('keeps a lost delete response recoverable after reload and prevents stale results after sign-out', async () => {
  const stub = vi.fn().mockResolvedValueOnce(Response.json({job_id: 'cleanup-1'}, {status: 202}))
    .mockRejectedValueOnce(new Error('offline'))
    .mockResolvedValueOnce(Response.json({job_id: 'cleanup-1', state: 'completed'}))
  vi.stubGlobal('fetch', stub)
  await expect(api.torrents.remove('a'.repeat(40), true)).rejects.toThrow('offline')
  expect(receipts()[0].state).toBe('unknown')
  vi.resetModules()
  const refreshed = await import('./storageReceipts')
  expect(refreshed.receipts()[0].state).toBe('unknown')
  await (await import('../api/client')).api.checkStorageJob('cleanup-1')
  expect(refreshed.receipts()[0].state).toBe('completed')
  refreshed.forgetReceipt()
  refreshed.recordOutcome('cleanup-1','failed')
  expect(refreshed.receipts()).toEqual([])
  expect(stub.mock.calls.filter(([,init]) => init?.method === 'DELETE')).toHaveLength(1)
})

it('rejects different job IDs, unsafe paths and expired entries', async () => {
  vi.useFakeTimers()
  expect(() => recordJobs(['../other'], 'import')).toThrow('Invalid')
  recordJobs(['job-7'], 'import')
  vi.stubGlobal('fetch',vi.fn().mockResolvedValueOnce(Response.json({job_id: 'job-8', state: 'completed'})))
  await expect(api.checkStorageJob('job-7')).rejects.toThrow('different job')
  expect(receipts()[0].state).toBe('unknown')
  vi.advanceTimersByTime(86400000)
  expireReceipts()
  expect(receipts()).toEqual([])
})
