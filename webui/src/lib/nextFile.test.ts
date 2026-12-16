import { it, expect } from 'vitest'
import { rankFiles, stillEligible } from './nextFile'
it('keeps existing priorities and unknown verification out of the hint', () => {
  const f = {
    path: '1.mkv',
    size_bytes: 100,
    index: 1,
    priority: 1,
    verified_bytes: 0,
  }
  const second = { ...f, path: '2.mkv', index: 2, verified_bytes: 80 }
  const input = [
    f,
    second,
    { ...f, priority: 0 },
    { ...f, priority: 2 },
    { ...f, verified_bytes: undefined },
    { ...f, verified_bytes: 100 },
    { ...f, path: '3.txt' },
  ]
  expect(rankFiles(input, 1, 1).map((r) => r.f.index)).toEqual([2, 1])
  expect(rankFiles(input, 1, 2).map((r) => r.f.index)).toEqual([1, 2])
  expect(rankFiles(input, 0, 1)[0].fits).toBeNull()
  expect(stillEligible(f, [{ ...f, priority: 0 }])).toBe(false)
  expect(stillEligible(f, [{ ...f, path: 'renamed' }])).toBe(false)
})
