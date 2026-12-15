import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { rotateTrackers } from '../api/trackerRotation'
import { PrivateTrackers } from './PrivateTrackers'

const a = '1'.repeat(40), b = '2'.repeat(40)
const hashes = [b, a], from = 'https://tracker.invalid/previous-key/announce', to = 'https://tracker.invalid/next-key/announce'
const body = { hashes, from, to }
const preview = {
  site: 'tracker.invalid', port: 443, receipt: 'r'.repeat(43),
  selection: [a, b].map(hash => ({ hash, tier: 1, trackers: 3 })),
}
const send = vi.fn()
function Subject({ items }: { items: string[] }) {
  const [busy, setBusy] = useState(false)
  return <PrivateTrackers hashes={items} busy={busy} setBusy={setBusy} inputStyle={{}} buttonStyle={() => ({})} />
}

function open() {
  const client = new QueryClient()
  client.setQueryData(['engine'], { backend: { type: 'torrentng' } })
  const content = (items: string[]) => <QueryClientProvider client={client}><Subject items={items} /></QueryClientProvider>
  const view = render(content(hashes))
  fireEvent.click(screen.getByText('Private trackers'))
  return (items: string[]) => view.rerender(content(items))
}

async function review() {
  fireEvent.change(screen.getByLabelText('Tracker URL'), { target: { value: from } })
  fireEvent.change(screen.getByLabelText('New tracker URL'), { target: { value: to } })
  send.mockResolvedValueOnce(Response.json(preview))
  fireEvent.click(screen.getByText('Preview'))
  return screen.findByText('Apply tracker changes')
}

beforeEach(() => {
  vi.stubGlobal('isSecureContext', true)
  vi.stubGlobal('fetch', send)
})
afterEach(() => {
  cleanup()
  send.mockReset()
  vi.unstubAllGlobals()
})

it('shows only the site and reviewed rows and clears both credentials after a commit', async () => {
  open()
  const apply = await review()
  expect(document.body.textContent).not.toContain('previous-key')
  expect(document.body.textContent).not.toContain('next-key')
  expect(document.body.textContent).toContain('tracker.invalid:443')
  const [url, options] = send.mock.calls[0]
  expect(url).toBe('/api/v1/private-trackers/rotate')
  expect(options).toMatchObject({ redirect: 'error', mode: 'same-origin', cache: 'no-store', headers: { 'X-TNG-CSRF': '1' } })
  expect(JSON.parse(options.body)).toEqual({ hashes: [a, b], from, to })
  send.mockResolvedValueOnce(Response.json({ applied: [a, b] }))
  fireEvent.click(apply)
  expect((await screen.findByRole('status')).textContent).toContain('Applied: 2')
  expect(JSON.parse(send.mock.calls[1][1].body).confirm).toBe(preview.receipt)
  for (const field of document.querySelectorAll<HTMLInputElement>('input[type=password]')) expect(field.value).toBe('')
})

it('discards the receipt on an edit and clears fields when selection changes', async () => {
  const change = open()
  await review()
  fireEvent.change(screen.getByLabelText('New tracker URL'), { target: { value: to + '2' } })
  expect(screen.queryByText('Apply tracker changes')).toBeNull()
  await review()
  change([a])
  expect(screen.queryByText('Apply tracker changes')).toBeNull()
  expect((screen.getByLabelText('New tracker URL') as HTMLInputElement).value).toBe('')
})

it('shows an interrupted commit without retrying or printing the raw response', async () => {
  open()
  const apply = await review()
  send.mockResolvedValueOnce(Response.json({ applied: [a], inspect: b, message: from }, { status: 409 }))
  fireEvent.click(apply)
  const error = await screen.findByRole('alert')
  expect(error.textContent).toContain(b)
  expect(error.textContent).toContain('Applied: 1')
  expect(error.textContent).not.toContain(from)
  expect(send).toHaveBeenCalledTimes(2)
})

it('never submits crossed sites, URL credentials, duplicate selections or unsecured URLs', async () => {
  for (const invalid of ['http://tracker.invalid/a', 'https://other.invalid/new', 'https://user@tracker.invalid/a', 'https://tracker.invalid:8000/a']) {
    await expect(rotateTrackers({ ...body, to: invalid })).rejects.toThrow()
  }
  await expect(rotateTrackers({ ...body, hashes: [a, a] })).rejects.toThrow()
  expect(send).not.toHaveBeenCalled()
})

it('rejects a review or a receipt acknowledgement for a different selection', async () => {
  send.mockResolvedValueOnce(Response.json({ ...preview, selection: preview.selection.slice(1) }))
  await expect(rotateTrackers(body)).rejects.toThrow()
  send.mockResolvedValueOnce(Response.json({ applied: [b] }))
  await expect(rotateTrackers(body, preview.receipt)).rejects.toThrow()
})

it('does not offer credential inputs over insecure HTTP', () => {
  vi.stubGlobal('isSecureContext', false)
  open()
  expect(screen.queryByLabelText('Tracker URL')).toBeNull()
})
