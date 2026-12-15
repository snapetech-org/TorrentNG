import { expect, it } from 'vitest'
import { selectionProgress } from './fileProgress'

it('separates selected bytes from verified bytes including skipped boundaries', () => {
  const files = [{ size_bytes: 32, priority: 2, verified_bytes: 32 }, { size_bytes: 16, priority: 0, verified_bytes: 3 }]
  expect(selectionProgress(files)).toEqual({ wanted: 32, done: 32, total: 48, verified: 35 })
  expect(selectionProgress(files.slice(0, 1))).toBeUndefined()
})
it('keeps unknown progress distinct from missing bytes and from completion', () => {
  expect(selectionProgress([{ size_bytes: 16, priority: 0 }])).toEqual({ wanted: 0, done: null, total: 16, verified: null })
})
