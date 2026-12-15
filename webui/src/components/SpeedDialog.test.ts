import { expect, it } from 'vitest'
import { bytesPerSecond } from './SpeedDialog'

it('converts KiB/s without losing existing odd-byte limits', () => {
  expect(bytesPerSecond('0')).toBe(0)
  expect(bytesPerSecond('1.5')).toBe(1536)
  expect(bytesPerSecond(String(1025 / 1024))).toBe(1025)
  for (const invalid of ['', '-1', '1e999', '0.0001', 'NaN']) {
    expect(() => bytesPerSecond(invalid)).toThrow()
  }
})
