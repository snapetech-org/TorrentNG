import { afterEach, describe, expect, it, vi } from 'vitest'
import { AlreadyAddedError, api } from './client'

describe('authentication API', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('writes only edited seeding limits and verifies the stored values', async () => {
    const stub = vi.fn().mockImplementation(async (_: string, init?: RequestInit) => init?.method === 'PUT'
      ? new Response(null, {status: 204})
      : Response.json({seed_time_limit: 20, seed_idle_limit: 45, seed_ratio_limit: -2}))
    vi.stubGlobal('fetch', stub)
    await api.torrents.setShareLimits(['a'], -2, undefined, 20)
    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({seed_ratio_limit: -2, seed_time_limit: 20})
    await expect(api.torrents.setShareLimits(['a'], undefined, 4.5)).rejects.toThrow('Invalid')
    await expect(api.torrents.setShareLimits(['a'], undefined, -1)).rejects.toThrow('did not confirm')
  })

  it('recognizes duplicate uploads without mistaking generic conflicts for a duplicate', async () => {
    const stub = vi.fn()
      .mockResolvedValueOnce(Response.json({code: 'ALREADY_ADDED'}, {status: 409}))
      .mockResolvedValueOnce(Response.json({error: {message: 'torrent ' + 'a'.repeat(40) + ' already added'}}, {status: 400}))
      .mockResolvedValueOnce(Response.json({code: 'CONFLICT'}, {status: 409}))
    vi.stubGlobal('fetch', stub)
    await expect(api.torrents.addMagnet('magnet:?')).rejects.toBeInstanceOf(AlreadyAddedError)
    await expect(api.torrents.addFile(new File(['data'], 'file.torrent'))).rejects.toBeInstanceOf(AlreadyAddedError)
    await expect(api.torrents.addMagnet('https://example.org/a.torrent')).rejects.toThrow('API 409')
  })

  it('shows the login retry delay when the server throttles attempts', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('Fails.', {
      status: 429,
      headers: { 'Retry-After': '60' },
    })))

    await expect(api.auth.login('admin', 'wrong')).rejects.toMatchObject({
      name: 'AuthError',
      message: 'Too many login attempts. Try again in 60 seconds.',
    })
  })

  it('uses a generic retry message when Retry-After is missing or invalid', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('Fails.', {
      status: 429,
      headers: { 'Retry-After': 'later' },
    })))

    await expect(api.auth.login('admin', 'wrong')).rejects.toMatchObject({
      name: 'AuthError',
      message: 'Too many login attempts. Please try again later.',
    })
  })

  it('normalizes malformed compatibility numbers before they reach the UI', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({
      total: 1,
      torrents: [{
        info_hash: 'a'.repeat(40),
        name: 'broken numeric payload',
        state: 'downloading',
        total_length: 'not-a-number',
        downloaded: 'Infinity',
        uploaded: -1,
        ratio: 'NaN',
        save_path: '/downloads',
        category: null,
        tags: [],
        added_at: 'NaN',
        completed_at: null,
        num_peers: 'Infinity',
        num_seeds: -4,
      }],
    }), { status: 200, headers: { 'Content-Type': 'application/json' } })))

    const result = await api.torrents.list()
    const [torrent] = result.torrents

    expect(torrent.size_bytes).toBe(0)
    expect(torrent.bytes_done).toBe(0)
    expect(torrent.up_total).toBe(0)
    expect(torrent.ratio).toBe(0)
    expect(torrent.creation_date).toBe(0)
    expect(torrent.peers_connected).toBe(0)
    expect(torrent.peers_complete).toBe(0)
    expect(Object.values(torrent).every(value => typeof value !== 'number' || Number.isFinite(value))).toBe(true)
  })

  it('saturates a finite compatibility ratio that would overflow when scaled', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({
      torrents: [{
        info_hash: 'b'.repeat(40),
        name: 'large ratio',
        state: 'seeding',
        total_length: 1,
        downloaded: 1,
        uploaded: 1,
        ratio: '1e308',
        save_path: '/downloads',
        tags: [],
      }],
    }), { status: 200, headers: { 'Content-Type': 'application/json' } })))

    const result = await api.torrents.list()
    const [torrent] = result.torrents

    expect(torrent.ratio).toBe(Number.MAX_SAFE_INTEGER)
    expect(Number.isFinite(torrent.ratio)).toBe(true)
  })
})

describe('torrent removal API', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('reports when a stale torrent was removed but its payload was unavailable', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, {
      status: 204,
      headers: { 'X-TNG-Payload-Deleted': 'false' },
    })))

    await expect(api.torrents.remove('a'.repeat(40), true)).resolves.toEqual({
      payloadDeleted: false,
    })
  })
})

describe('download order and sharing policy', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('requires an explicit choice for a mixed selection and rejects ambiguous negative ratios', async () => {
    const request = vi.fn()
    vi.stubGlobal('fetch', request)
    await expect(api.torrents.setSequential(['a', 'b'])).rejects.toThrow('Choose On or Off')
    await expect(api.torrents.setShareLimits(['a'], -0.5)).rejects.toThrow('Invalid ratio')
    expect(request).not.toHaveBeenCalled()
  })

  it('reads back the requested change and safely retries only unconfirmed items', async () => {
    const states: Record<string, boolean> = { a: false, b: false }
    const writes: string[] = []
    let dropped = false
    vi.stubGlobal('fetch', vi.fn(async (url: string | URL, init?: RequestInit) => {
      const id = String(url).split('/').at(-2)!
      if (init?.method === 'PUT') {
        writes.push(id)
        if (id === 'b' && !dropped) dropped = true
        else states[id] = JSON.parse(String(init.body)).sequential_download
        return new Response(null, { status: 204 })
      }
      return Response.json({ sequential_download: states[id] })
    }))
    await expect(api.torrents.setSequential(['a', 'b'], true)).rejects.toThrow('Confirmed 1 of 2')
    await api.torrents.setSequential(['a', 'b'], true)
    expect(writes).toEqual(['a', 'b', 'b'])
    expect(states).toEqual({ a: true, b: true })
    await api.torrents.setSequential(['a'])
    expect(states).toEqual({ a: false, b: true })
    await api.torrents.setSequential(['a'])
    expect(states).toEqual({ a: true, b: true })
  })
})
