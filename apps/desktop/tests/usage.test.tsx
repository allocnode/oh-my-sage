// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { invoke } from '@tauri-apps/api/core'
import { UsageMeters } from '../src/components/UsageMeters'

declare const jsdom: { window: Window }
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => true }))
const t = (_: string, en: string) => en
const config = { agent: 'agy' as const, baseURL: '', apiKey: '', model: 'gemini-pro-orchestrator' }
const current = { id: config.model, name: 'Carbon', contextWindow: 1000, catalogEstimate: true }
const thread = {
  id: 'demo',
  name: 'chat',
  messages: [],
  tokens: 250,
  provider: JSON.stringify(['agy', config.model]),
}
const button = (name: RegExp) => screen.getByRole('button', { name })
beforeEach(() => {
  vi.stubGlobal('localStorage', jsdom.window.localStorage)
})
afterEach(() => {
  cleanup()
  vi.resetAllMocks()
  localStorage.clear()
  vi.unstubAllGlobals()
})

test('reported tokens follow the model, drafts reduce the estimate, manual windows are per model', () => {
  const p = { config, current, t, thread, ask: 'test' }
  const view = render(<UsageMeters {...p} />)
  fireEvent.click(button(/Context left · ~74.9%/))
  expect(screen.getByText(/Neon or Carbon/)).toBeTruthy()
  fireEvent.change(screen.getByRole('spinbutton'), { target: { value: '502' } })
  fireEvent.click(button(/^Apply$/))
  expect(button(/Context left · ~50%/)).toBeTruthy()
  view.rerender(
    <UsageMeters
      key="different"
      {...p}
      ask=""
      config={{ ...config, model: 'other' }}
      current={{ ...current, id: 'other' }}
    />,
  )
  expect(button(/Context left · ~100%/)).toBeTruthy()
})

test('OpenCode sidebar keeps other providers separate even with a depleted quota', async () => {
  vi.mocked(invoke).mockResolvedValueOnce({
    remaining: 0,
    windows: [{ name: '5h', remaining: 0 }],
    others: [{ source: 'Other', windows: [{ name: '7d', remaining: 95 }] }],
  })
  render(
    <UsageMeters
      t={t}
      config={{ ...config, agent: 'opencode', model: 'cursor/example' }}
      ask=""
      thread={thread}
    />,
  )
  fireEvent.click(await screen.findByRole('button', { name: 'Quota left 0%' }))
  expect(screen.getByText('Other')).toBeTruthy()
  expect(screen.getByText('95%')).toBeTruthy()
  expect(invoke).toHaveBeenCalledWith('assistant_quota', { provider: 'opencode', model: 'cursor/example' })
})

test('a previous API rate is never shown as the balance of another account', () => {
  const rate = { remaining: 20, at: Date.now(), name: 'tokens' as const }
  const a = { model: 'x', apiKey: '', baseURL: 'https://fixture.invalid' }
  const p = { config: a, t, ask: '', thread: { ...thread, provider: JSON.stringify([a.baseURL, 'x']), rate } }
  const view = render(<UsageMeters {...p} />)
  expect(button(/Last rate headroom 20%/)).toBeTruthy()
  view.rerender(<UsageMeters {...p} config={{ ...a, baseURL: 'https://other.invalid' }} />)
  expect(button(/Quota details/)).toBeTruthy()
  expect(button(/Unknown limit/)).toBeTruthy()
})

test('automatic agy displays both pools and a conservative window without changing model', async () => {
  vi.mocked(invoke).mockResolvedValueOnce({
    remaining: null,
    reason: 'select_model',
    windows: [
      { name: 'Gemini', remaining: 75 },
      { name: 'Claude / GPT', remaining: 95 },
    ],
  })
  render(
    <UsageMeters
      config={{ ...config, model: '' }}
      thread={thread}
      ask=""
      t={t}
      models={[current, { id: 'alt', name: 'alt', contextWindow: 800 }]}
    />,
  )
  fireEvent.click(await screen.findByRole('button', { name: 'Lowest quota left 75%' }))
  expect(screen.getByText('Claude / GPT')).toBeTruthy()
  expect(screen.getByText('Gemini')).toBeTruthy()
  fireEvent.click(button(/Context left · ~100%/))
  expect(screen.getByText(/smallest known window/)).toBeTruthy()
  expect(screen.getByText('800 / 800 tokens')).toBeTruthy()
})
