import { afterEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import type { EngineDiagnostics } from '../api/client'
import { SupportReport, supportSnapshot } from './SupportReport'

function response(tcp4 = 3) {
  return {
    backend: {
      type: 'torrentng', peer_listener_healthy: true,
      capabilities: { supports_categories: true, supports_tags: { error: 'private' }, private: true },
      inbound_handshakes: { tcp4, tcp6: -1, utp4: 'private', utp6: 0, since_ms: 12345, listen_port: 8888 },
    },
    provenance: {
      daemon_version: '1.0.0', sidecar_version: '2.2.0-private', patch_set: ['private'],
      libtorrent_version: { token: 'private' },
    },
    capabilities: [{ key: 'private', detail: { message: 'private' } }],
    http: { proxy_address: { value: 'private' } },
    drift: [{ name: 'private', value: ['private'] }],
  } as unknown as EngineDiagnostics
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

it('discards nested private values, unknown keys, free text, negative counts, ports and timestamps', () => {
  const data = response()
  data.backend.type = 'private'
  const safe = supportSnapshot(data)
  expect(safe.build).toEqual({ engine: 'other', daemon: '1.0.0', sidecar: null, rtorrent: null, libtorrent: null })
  expect(safe.incoming).toEqual({ listener_healthy: true, tcp4: 3, tcp6: null, utp4: null, utp6: 0 })
  expect(safe.features.supports_categories).toBe(true)
  expect(safe.features.supports_tags).toBeNull()
  expect(JSON.stringify(safe)).not.toContain('private')
})

it('copies only the displayed sections from a stable snapshot, even while the dashboard refreshes', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined)
  vi.stubGlobal('navigator', { clipboard: { writeText } })
  const view = render(<SupportReport data={response()} />)
  fireEvent.click(screen.getByText('Prepare support report'))
  const preview = () => (screen.getByLabelText('Support report preview') as HTMLTextAreaElement).value
  expect(preview()).not.toContain('tcp4')
  view.rerender(<SupportReport data={response(55)} />)
  fireEvent.click(screen.getByLabelText('Listener health and handshake counts'))
  fireEvent.click(screen.getByLabelText('Client and versions'))
  expect(JSON.parse(preview()).incoming.tcp4).toBe(3)
  expect(preview()).not.toContain('daemon')
  expect(writeText).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Copy report'))
  await screen.findByText('Report copied.')
  expect(writeText).toHaveBeenCalledWith(preview())
  fireEvent.click(screen.getByText('Close support report'))
  fireEvent.click(screen.getByText('Prepare support report'))
  expect(preview()).not.toContain('tcp4')
  fireEvent.click(screen.getByLabelText('Listener health and handshake counts'))
  expect(JSON.parse(preview()).incoming.tcp4).toBe(55)
})

it('offers manual selection when clipboard access fails and disables empty exports', async () => {
  vi.stubGlobal('navigator', { clipboard: { writeText: () => Promise.reject(new Error('private')) } })
  render(<SupportReport data={response()} />)
  fireEvent.click(screen.getByText('Prepare support report'))
  fireEvent.click(screen.getByText('Copy report'))
  await screen.findByText(/copy the text manually/)
  expect(document.body.textContent).not.toContain('private')
  fireEvent.click(screen.getByLabelText('Client and versions'))
  fireEvent.click(screen.getByLabelText('Supported controls'))
  expect(screen.queryByText('Copy report')).toBeNull()
})
