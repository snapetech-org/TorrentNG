import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import MigrationPanel, { parseReport } from './MigrationPanel'
import { api } from '../api/client'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

const report = {
  skipped: 1, target_count: 0,
  items: Array.from({ length: 27 }, (_, i) => ({
    identity: { v1: i.toString(16).padStart(40, '0'), v2: null },
    decision: 'multiple_active', session_decision: 'conflicting_tracker',
    shares_files: false, sources: ['QBittorrent', 'RTorrent'], bytes: 8,
  })),
}

it('rejects arbitrary report labels and malformed identities', () => {
  expect(() => parseReport({ ...report, items: [{ ...report.items[0], decision: 'unsafe' }] })).toThrow()
  expect(() => parseReport({ ...report, items: [{ ...report.items[0], identity: { v1: 'a', v2: null } }] })).toThrow()
})

it('loads on demand, pages and searches without issuing transfer commands', async () => {
  const load = vi.spyOn(api, 'migrationInventory').mockResolvedValue(report)
  render(<MigrationPanel />)
  expect(load).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Load server inventory'))
  await screen.findByText(report.items[0].identity.v1)
  expect(screen.getAllByText('Multiple active owners')).toHaveLength(25)
  fireEvent.click(screen.getByText('Next'))
  expect(screen.getAllByText('Tracker differences')).toHaveLength(2)
  fireEvent.change(screen.getByRole('searchbox'), { target: { value: '000000000000000000000000000000000000000f' } })
  expect(screen.getAllByText('Tracker differences')).toHaveLength(1)
  expect(load).toHaveBeenCalledTimes(1)
})
