// @vitest-environment jsdom
import { beforeEach, afterEach, vi, test, expect } from 'vitest'
import { render, screen, fireEvent, cleanup } from '@testing-library/react'
import { ModelEditor, type Model } from '../src/components/Chat'
import { normalizeModel } from '../src/components/AgentChooser'
import { example } from '../src/lib/model'

const { agents, models } = vi.hoisted(() => ({ agents: vi.fn(), models: vi.fn() }))
vi.mock('../src/lib/native', () => ({ native: { agents, models } }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
const t = (_: string, b: string) => b
const blank: Model = { baseURL: 'https://api.openai.com/v1', model: '', apiKey: '', allowReads: false }
const enabled = {
  agents: [
    { id: 'codex', callable: true },
    { id: 'opencode', callable: true },
    { id: 'claude', installed: true, callable: false },
  ],
}
const show = (config: Model = blank) => {
  const save = vi.fn()
  render(<ModelEditor config={config} t={t} draft={example(t)} save={save} close={() => {}} />)
  return save
}
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const toggle = (name: string) => screen.getByRole('switch', { name })

beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
  agents.mockReset().mockResolvedValue(enabled)
  models.mockReset().mockResolvedValue(['provider/test', 'other/reply'])
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('fresh setup prefers an installed agent without showing API fields or sending a prompt', async () => {
  const save = show()
  expect(await screen.findByRole('button', { name: 'Codex' })).toHaveProperty('ariaPressed', 'true')
  expect(screen.queryByLabelText('API key')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Claude Code' })).toBeNull()
  expect(models).not.toHaveBeenCalled()
  fireEvent.click(toggle('Share the attached draft only'))
  click('Apply')
  expect(save).toHaveBeenCalledWith({ ...blank, agent: 'codex', baseURL: '' }, true)
})

test('OpenCode search filters provider models, leaves the network idle until opened and applies the selection', async () => {
  const save = show({ ...blank, agent: 'opencode', model: 'provider/test', baseURL: '', allowReads: true })
  expect(await screen.findByRole('button', { name: 'OpenCode' })).toHaveProperty('ariaPressed', 'true')
  expect(models).not.toHaveBeenCalled()
  click('Choose model')
  await screen.findByRole('button', { name: 'other/reply' })
  fireEvent.change(screen.getByLabelText('Search models'), { target: { value: 'other' } })
  expect(screen.queryByRole('button', { name: 'provider/test' })).toBeNull()
  click('other/reply')
  expect(toggle('Allow home data queries').getAttribute('aria-checked')).toBe('false')
  click('Apply')
  expect(save).toHaveBeenCalledWith({ ...blank, agent: 'opencode', baseURL: '', model: 'other/reply' }, false)
})

test('saved API setup survives detection and authorizations are cleared when choosing a different agent', async () => {
  const save = show({ ...blank, model: 'my-model', apiKey: 'fixture-key', allowReads: true })
  expect(await screen.findByLabelText('API key')).toHaveProperty('value', 'fixture-key')
  click('OpenCode')
  expect(toggle('Allow home data queries').getAttribute('aria-checked')).toBe('false')
  fireEvent.click(toggle('Share the attached draft only'))
  click('Codex')
  expect(toggle('Share the attached draft only').getAttribute('aria-checked')).toBe('false')
  click('Custom API')
  expect(screen.getByLabelText('API key')).toHaveProperty('value', '')
  expect(screen.getByLabelText('Model ID')).toHaveProperty('value', '')
  expect(save).not.toHaveBeenCalled()
})

test('an empty detection can retry and failed model discovery can be retried or left on default', async () => {
  agents.mockRejectedValueOnce(Error('private path'))
  models.mockRejectedValueOnce(Error('private info'))
  const save = show()
  await screen.findByText('No compatible assistant found')
  click('Detect assistants again')
  await screen.findByRole('button', { name: 'OpenCode' })
  click('OpenCode')
  click('Choose model')
  await screen.findByRole('button', { name: 'No models returned. Try again' })
  expect(document.body.textContent).not.toContain('private')
  click('No models returned. Try again')
  await screen.findByRole('button', { name: 'provider/test' })
  click('OpenCode default')
  click('Apply')
  expect(save).toHaveBeenCalledWith({ ...blank, agent: 'opencode', baseURL: '' }, false)
})

test('a stale agent choice is preserved and explained without replacing it with another provider', async () => {
  show({ ...blank, agent: 'claude' })
  expect((await screen.findByRole('alert')).textContent).toContain('Claude Code')
  expect(screen.getByRole('button', { name: 'Codex' })).toHaveProperty('ariaPressed', 'false')
  expect(normalizeModel({ ...blank, agent: 'claude', apiKey: 'old' })).toMatchObject({
    agent: 'claude',
    apiKey: '',
    baseURL: '',
  })
  expect(() =>
    normalizeModel({ ...blank, baseURL: 'https://user:password@example.test/v1', model: 'ok' }),
  ).toThrow()
})
