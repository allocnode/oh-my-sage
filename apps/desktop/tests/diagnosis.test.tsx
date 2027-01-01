// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { test, expect, vi, afterEach } from 'vitest'
import { Trace, HistoryReport } from '../src/components/Diagnostics'
import { diagnostics } from '../src/lib/diagnosis'

const { read, graph } = vi.hoisted(() => ({ read: vi.fn(), graph: vi.fn() }))
vi.mock('../src/lib/native', () => ({
  native: {
    read,
    graph,
    rules: async () => ({ graphs: [{ id: 'b', name: 'Other' }] }),
    devices: async () => ({ devices: [] }),
  },
}))
const t = (_: string, en: string) => en
const rule = { id: 'a', name: 'Hall', enable: true }
afterEach(() => {
  cleanup()
  vi.resetAllMocks()
})

test('distinguishes unavailable logs from no recorded activity, and current state from history', () => {
  const info = diagnostics(
    {
      rule,
      data: {
        enable: false,
        history: { available: false, events: [] },
        current: {
          conditions: [{ nodeId: 'privateName', reason: 'stale_property' }],
          comparisons: [{ nodeId: 'x', matches: false, sampleAfterReceipt: true }],
        },
      },
      devices: [],
    },
    t,
  )
  expect(info.alerts.join(' ')).toMatch(/Disabled.*unavailable.*later reading/)
  expect(info.alerts.join(' ')).not.toContain('No matching entries')
  expect(JSON.stringify(info)).not.toMatch(/privateName|stale_property/)
  expect(info.states[0][1]).toContain('Stale')
  const empty = diagnostics({ rule, data: { history: { available: true, events: [] } }, devices: [] }, t)
  expect(empty.alerts.join(' ')).toContain('No matching entries')
})

test('re-reads the selected time window, never mislabels an event with a different graph revision', async () => {
  const data = {
    hash: 'old',
    history: { available: true, events: [{ at: 1790000000000, kind: 'receipt', nodeId: 'A' }] },
  }
  read.mockResolvedValue(data)
  graph.mockResolvedValue({ hash: 'new', graph: { id: 'a', nodes: [{ id: 'A', type: 'deviceOutput' }] } })
  render(<Trace t={t} rule={rule} />)
  expect(await screen.findByText(/Matching rule revision unavailable/)).toBeTruthy()
  fireEvent.click(screen.getByText('15 min'))
  await waitFor(() =>
    expect(read).toHaveBeenCalledWith('trace', { id: 'a', minutes: 15, limit: 500, allowHa: false }),
  )
  expect(await screen.findByText('Receipt · Unnamed card')).toBeTruthy()
})

test('repeated values collapse within each property, gaps and errors stay visible', () => {
  const p = { name: 'on', siid: 2, piid: 1, source: 'hub', value: true }
  render(
    <HistoryReport
      t={t}
      data={{
        retentionLimited: true,
        readings: [p, { ...p, piid: 2 }, p, { ...p, error: 'device_offline' }, p],
      }}
    />,
  )
  expect(screen.getAllByText('On')).toHaveLength(4)
  fireEvent.click(screen.getByText('Hide repeated values'))
  expect(screen.getAllByText('On')).toHaveLength(3)
  expect(screen.getByText(/Offline. Check power/)).toBeTruthy()
  expect(screen.getByText(/outside the retention window/)).toBeTruthy()
})
test('a second output is only shown as an unmet condition on a query card', () => {
  const graph = {
    id: rule.id,
    nodes: [
      { id: 'a', type: 'deviceGet', props: { did: 'd', siid: 2, piid: 1 } },
      { id: 'b', type: 'condition' },
    ],
  }
  const events = [
    { kind: 'link', at: 1, fromNode: 'a', fromPort: 'output2', toNode: 'b' },
    { kind: 'link', at: 2, fromNode: 'b', fromPort: 'output2', toNode: 'a' },
  ]
  const report = diagnostics({ rule, devices: [], graph, data: { history: { available: true, events } } }, t)
  expect(report.events[0].label).toContain('Unmet')
  expect(report.events[1].label).not.toContain('Unmet')
})
