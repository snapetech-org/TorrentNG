import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { FilterBar } from './FilterBar'

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

it('cancels pending text when a result is opened and never writes the previous filter back', () => {
  vi.useFakeTimers()
  const onChange = vi.fn()
  const view = render(<FilterBar params={{}} onChange={onChange} />)
  const field = screen.getByRole('searchbox') as HTMLInputElement
  fireEvent.change(field, { target: { value: 'typing' } })
  view.rerender(<FilterBar params={{ filter: 'selected result' }} onChange={onChange} />)
  vi.advanceTimersByTime(400)
  expect(field.value).toBe('selected result')
  expect(onChange).not.toHaveBeenCalled()
  fireEvent.change(field, { target: { value: 'new' } })
  fireEvent.change(field, { target: { value: 'new query' } })
  vi.advanceTimersByTime(199)
  expect(onChange).not.toHaveBeenCalled()
  vi.advanceTimersByTime(1)
  expect(onChange).toHaveBeenCalledExactlyOnceWith({ filter: 'new query', offset: 0 })
  fireEvent.change(field, { target: { value: 'cancel this' } })
  fireEvent.click(screen.getByRole('button', { name: 'Clear torrent search' }))
  vi.advanceTimersByTime(400)
  expect(onChange).toHaveBeenCalledTimes(2)
  expect(onChange).toHaveBeenLastCalledWith({ filter: undefined, offset: 0 })
})
