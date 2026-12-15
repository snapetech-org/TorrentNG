import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { RemovalActions, SharedFiles } from './TransferInsights'

afterEach(() => { cleanup(); vi.useRealTimers() })
describe('Removal review', () => {
  it('only sends the original removal once after a full grace period', () => {
    vi.useFakeTimers()
    const action = vi.fn()
    const {rerender, unmount} = render(<RemovalActions key="a" keep={action} disabled={false}>Delete files</RemovalActions>)
    const start = () => fireEvent.click(screen.getByText('Remove torrent (keep files)'))
    const tick = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })
    start()
    expect(screen.queryByText('Delete files')).toBeNull()
    tick(7999)
    fireEvent.click(screen.getByText('Undo'))
    tick(5000)
    start()
    rerender(<RemovalActions key="b" keep={action} disabled={false}>Delete files</RemovalActions>)
    tick(9000)
    expect(action).not.toHaveBeenCalled()
    start()
    tick(8000)
    expect(action).toHaveBeenCalledTimes(1)
    start()
    fireEvent.click(screen.getByText('Remove now'))
    tick(9000)
    expect(action).toHaveBeenCalledTimes(2)
    start()
    unmount()
    tick(9000)
    expect(action).toHaveBeenCalledTimes(2)
  })
  it('explains ownership conflicts between two selected torrents', () => {
    render(<SharedFiles impact={{logical_bytes: 1024, exclusive_paths_bytes: 0, shared_bytes: 1024,
      shared_files: 1, shared_with_selection: 1, owners_truncated: false, other_torrents: []}} />)
    expect(screen.getByText(/items in this selection/)).toBeTruthy()
    expect(screen.queryByText('Other torrents using these files')).toBeNull()
  })
})
