import { describe, expect, it } from 'vitest'
import { folderContents, destination, priorityChanges } from './ChooseFiles'

describe('choose files before starting', () => {
  const root = (path: string) => ({path, ok: true, total_bytes: 10, used_bytes: 2, used_percent: 20, available_bytes: 8, error: null, readonly: false})
  it('chooses the closest destination without confusing adjacent directory names', () => {
    const roots = [root('/data'), root('/data/TV/')]
    expect(destination(roots, '/data/TV/show')?.path).toBe('/data/TV/')
    expect(destination(roots, '/data/TV2')?.path).toBe('/data')
    expect(destination(roots, '/data2')).toBeUndefined()
    expect(destination(roots, '')).toBeUndefined()
  })
  it('keeps sibling folders separate while using original file indices', () => {
    const files = ['show/disc1/a', 'show/disc2/b', 'shows/c', 'show/disc1/d', 'cover'].map((path, i) => ({
      path, priority: 1, index: i * 3, size_bytes: 1, is_created: false, completed_chunks: 0, size_chunks: 1,
    }))
    const folders = folderContents(files, 'show/')
    expect(folders.map(([path, rows]) => [path, rows.map(f => f.index)])).toEqual([
      ['show/disc1/', [0, 9]], ['show/disc2/', [3]],
    ])
  })

  it('can retry partial changes without resetting high priorities or treating row offsets as indexes', () => {
    const files = [0, 2, 1, 0].map((priority, i) => ({ priority, index: i + 4, path: String(i), size_bytes: 9, is_created: false, completed_chunks: 0, size_chunks: 9 }))
    expect(priorityChanges(files, new Set([6, 7]))).toEqual([{ids: [4], priority: 1}, {ids: [6], priority: 0}])
  })
})
