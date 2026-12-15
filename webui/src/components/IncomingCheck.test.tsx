import { act, fireEvent, render, screen, cleanup } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { countsSince, IncomingCheck } from './IncomingCheck'
import { api, type EngineDiagnostics } from '../api/client'

const initial = {since_ms: 4, tcp4: 6, tcp6: 1, utp4: 0, utp6: 8, listen_port: 6001}
afterEach(() => {cleanup(); vi.restoreAllMocks(); vi.useRealTimers()})
it('rejects a listener restart, a changed port or a counter reset', () => {
  expect(countsSince(initial, {...initial, tcp4: 8, utp6: 9})).toEqual([2,0,0,1])
  for (const diff of [{since_ms: 5}, {listen_port: 9}, {tcp4: 2}, {listen_port: null}]) {
    expect(countsSince(initial, {...initial, ...diff})).toBeUndefined()
  }
})
it('waits for user action and reports a bounded observation without claiming an open public port', async () => {
  vi.useFakeTimers()
  const backend = {peer_listener_healthy: true, inbound_handshakes: initial, type: 'torrentng', capabilities: {}} as EngineDiagnostics['backend']
  const check = vi.spyOn(api,'engine').mockResolvedValue({backend} as EngineDiagnostics)
  render(<IncomingCheck backend={backend} />)
  expect(check).not.toHaveBeenCalled()
  await act(async () => {fireEvent.click(screen.getByRole('button'))})
  check.mockResolvedValue({backend: {...backend,inbound_handshakes:{...initial, tcp4: 8}}} as EngineDiagnostics)
  await act(async () => {await vi.advanceTimersByTimeAsync(61000)})
  expect(screen.getByText('TCP IPv4 · 2')).toBeTruthy()
  expect(screen.getByRole('status').textContent).toContain('still unknown')
  expect(check).toHaveBeenCalledTimes(13)
})
