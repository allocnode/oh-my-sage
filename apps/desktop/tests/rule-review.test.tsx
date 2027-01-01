// @vitest-environment jsdom
import { fireEvent, screen, render, cleanup } from '@testing-library/react'
import { test, expect, vi, afterEach } from 'vitest'
import { RuleReview } from '../src/components/RuleReview'
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
const target = { id: 'unit', name: 'Lights', enable: true }
const base = { baseHash: '1', baseLayoutHash: '2', session: '3' }
const versions = [{ key: 'v1', name: 'Lights', enabled: false, changed: 1, time: 12340000 }]
const props = {
  target,
  t: (_: string, en: string) => en,
  studio: true,
  restored: vi.fn(),
  close: vi.fn(),
  find: vi.fn(),
}
afterEach(() => {
  cleanup()
  vi.clearAllMocks()
})
test('preview the change before sending the selected revision with its current base', async () => {
  invoke.mockResolvedValueOnce({ base, versions }).mockResolvedValueOnce(null)
  render(<RuleReview {...props} />)
  fireEvent.click(await screen.findByText('Restore this version'))
  expect(screen.getByText(/Disable rule/)).toBeTruthy()
  expect(invoke).toHaveBeenCalledTimes(1)
  fireEvent.click(screen.getByText('Confirm restore'))
  expect(invoke).toHaveBeenLastCalledWith('restore_rule', { id: 'unit', key: 'v1', base })
})
test('changed base requires a fresh comparison and never repeats a write', async () => {
  invoke
    .mockResolvedValueOnce({ base, versions })
    .mockRejectedValueOnce('editor_conflict')
    .mockResolvedValueOnce({ base, versions: [] })
  render(<RuleReview {...props} />)
  fireEvent.click(await screen.findByText('Restore this version'))
  fireEvent.click(screen.getByText('Confirm restore'))
  await screen.findByText(/rule has changed/)
  fireEvent.click(screen.getByText('Refresh'))
  await screen.findByText(/No previous versions/)
  expect(invoke.mock.calls.map(([method]) => method)).toEqual([
    'rule_versions',
    'restore_rule',
    'rule_versions',
  ])
})
test('partial diagnostics retain names and linked rules without raw field IDs', async () => {
  invoke.mockResolvedValueOnce({
    enabled: 2,
    incomplete: true,
    alerts: [{ type: 'different_values', writers: [{ rule: 'Sunrise', ruleId: 'a', constant: true }] }],
    dependencies: [{ fromRuleId: 'a', fromRule: 'Sunrise', toRuleId: 'b', toRule: 'Shades' }],
  })
  render(<RuleReview {...props} target="conflicts" />)
  await screen.findByText(/checks were incomplete/)
  expect(screen.getByText('Sunrise · On')).toBeTruthy()
  fireEvent.click(screen.getByText('Shades'))
  expect(props.find).toHaveBeenCalledWith('b')
})
