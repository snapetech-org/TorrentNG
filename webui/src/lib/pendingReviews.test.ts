import { expect, it, vi } from 'vitest'
import { storeReviews, pendingReviews } from './pendingReviews'

it('keeps only bounded, unique, expiring hashes in the current tab', () => {
  const hash = 'c'.repeat(40)
  const long = 'a'.repeat(64)
  storeReviews([hash, hash, 'magnet:?secret', long])
  expect(pendingReviews()).toEqual([hash, long])
  expect(JSON.stringify(sessionStorage)).not.toContain('secret')
  const clock = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 86400001)
  expect(pendingReviews()).toEqual([])
  clock.mockRestore()
  storeReviews([hash])
  storeReviews([])
  expect(pendingReviews()).toEqual([])
})
