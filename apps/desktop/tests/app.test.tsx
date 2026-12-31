// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { version } from '../package.json'
import { App } from '../src/App'
import type { ChatEvent, ChatOptions } from '../src/lib/chat'
import { offline, type Comparison, type Draft, type Report } from '../src/lib/model'

const { compare, restore, status, stream } = vi.hoisted(() => ({
  compare: vi.fn<(draft: Draft) => Promise<Comparison>>(),
  status: vi.fn(),
  restore: vi.fn(),
  stream: vi.fn<(options: ChatOptions) => AsyncIterable<ChatEvent>>(),
}))
vi.mock('../src/lib/native', () => ({
  native: {
    status,
    compare,
    restore,
    startup: async () => false,
    silentStart: async () => false,
  },
}))
vi.mock('../src/lib/chat', () => ({ streamChat: stream }))

declare const jsdom: { window: Window }
const historyKey = 'sage.desktop.history.v1'
const key = 'mock-session-key'
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const input = (name: string, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } })

function open(remember = false) {
  localStorage.setItem('sage.setup.v1', 'later')
  localStorage.setItem('sage.desktop.preferences.v1', JSON.stringify({ language: 'en', remember }))
  render(<App />)
}

async function openConnected() {
  localStorage.setItem('sage.setup.v1', 'nas')
  localStorage.setItem('sage.desktop.preferences.v1', JSON.stringify({ language: 'en' }))
  restore.mockResolvedValue({ mode: 'shared', connected: true, responsive: true })
  render(<App />)
  await screen.findByLabelText('Message')
}

function configure() {
  expect(screen.getByRole('dialog', { name: 'Chat model' })).toBeTruthy()
  input('Base URL', 'https://example.invalid/v1/')
  input('Model ID', 'test-model')
  input('API key', key)
  expect(screen.queryByRole('switch', { name: 'Allow home data queries' })).toBeNull()
  click('Apply')
}

async function* reply({ messages, message, onMessages }: ChatOptions): AsyncGenerator<ChatEvent> {
  const seq = messages.length
  const content = 'Mock answer'
  yield { type: 'thinking', content }
  onMessages?.([
    ...messages,
    { seq, role: 'user', timestamp: '', content: message },
    { seq: seq + 1, role: 'assistant', timestamp: '', content },
  ])
  yield { type: 'complete', message: content }
}

beforeEach(() => {
  vi.resetAllMocks()
  // Force jsdom's in-memory stores even on Node versions with a Web Storage global.
  vi.stubGlobal('localStorage', jsdom.window.localStorage)
  vi.stubGlobal('sessionStorage', jsdom.window.sessionStorage)
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
  vi.stubGlobal('matchMedia', (media: string) => ({
    media,
    matches: false,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
  }))
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(Error('unexpected network')))
  status.mockResolvedValue(offline)
  stream.mockImplementation(reply)
})

afterEach(() => {
  cleanup()
  expect(fetch).not.toHaveBeenCalled()
  localStorage.clear()
  sessionStorage.clear()
  vi.unstubAllGlobals()
})

const delayField = () => screen.getByRole('spinbutton', { name: 'New delay in seconds' })
function changeDelay(value: string) {
  const field = delayField()
  fireEvent.change(field, { target: { value } })
  fireEvent.blur(field)
}

test('the sidebar and settings show the desktop package version', async () => {
  open()
  expect(await screen.findByText(version)).toBeTruthy()
  click('Settings')
  expect((await screen.findByRole('dialog')).querySelector('.prefs-signature span')?.textContent).toBe(version)
})

test('an offline example compares a new delay, keeps the original and attaches the edited draft', async () => {
  const before: Report = {
    actions: [],
    timeline: [],
    warnings: [],
    complete: true,
    windowSufficient: true,
    disabled: false,
    timelineTruncated: false,
  }
  const after: Report = {
    ...before,
    actions: [{ at: 420000, time: '00:06:00.000', node: 'off', did: 'lamp', siid: 2, piid: 1, value: false }],
  }
  compare.mockResolvedValue({
    before,
    after,
    changed: true,
    complete: true,
    equivalent: false,
    execute: false,
  })
  open()
  click('Simulate a hallway light')
  changeDelay('240')
  click('Run')
  expect(await screen.findByText('Turn off hallway light')).toBeTruthy()
  expect(screen.getByText('00:06:00')).toBeTruthy()
  const draft = compare.mock.lastCall![0]
  expect(draft.before.nodes.find((n) => n.id === 'wait')?.props?.timeout).toBe(120000)
  expect(draft.after.nodes.find((n) => n.id === 'wait')?.props?.timeout).toBe(240000)
  click('Discuss')
  expect(screen.getByRole('button', { name: 'Hallway light' })).toBeTruthy()
  expect(stream).not.toHaveBeenCalled()
  click('Send')
  configure()
  click('Send')
  await screen.findByRole('button', { name: 'Manage chat' })
  expect(stream.mock.calls[0][0]).toMatchObject({ draft, allowReads: false })
})

test('a late simulation failure cannot override newer feedback or discard an edited example', async () => {
  let failFirst!: (error: Error) => void
  compare
    .mockReturnValueOnce(
      new Promise((_, reject) => {
        failFirst = reject
      }),
    )
    .mockRejectedValue(Error('simulation_failed'))
  open()
  click('Simulation')
  await waitFor(() => expect(compare).toHaveBeenCalledOnce())
  changeDelay('90')
  const warning = 'Check the graph and scenario inputs.'
  await screen.findByText(warning)
  await act(async () => failFirst(Error('invalid_graph')))
  expect(screen.getByRole('alert').textContent).toBe(warning)

  click('New chat')
  click('Simulate a hallway light')
  expect(screen.getByRole('dialog', { name: 'Replace current draft?' })).toBeTruthy()
  click('Cancel')
  click('Simulation')
  expect(delayField()).toHaveProperty('value', '90')
  click('New chat')
  click('Simulate a hallway light')
  click('Replace')
  expect(delayField()).toHaveProperty('value', '300')
})

test('a missing model opens settings without sending or discarding the message', async () => {
  open(true)
  const question = 'Is the hallway light on?'
  input('Message', question)
  click('Send')
  expect(stream).not.toHaveBeenCalled()
  configure()
  expect(screen.getByDisplayValue(question)).toBeTruthy()
  click('Send')
  await screen.findByRole('button', { name: question })
  expect(stream).toHaveBeenCalledTimes(1)
  expect(stream.mock.calls[0][0]).toMatchObject({
    message: question,
    messages: [],
    allowReads: false,
    config: { model: 'test-model', apiKey: key, baseURL: 'https://example.invalid/v1' },
  })
  expect(localStorage.getItem(historyKey)).toContain('Mock answer')
  expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(key)
  click('New chat')
  expect(screen.queryByText('Mock answer')).toBeNull()
  click(question)
  expect(screen.getByText('Mock answer')).toBeTruthy()
  click('Manage chat')
  click('Delete chat')
  expect(screen.getByText('No conversations yet')).toBeTruthy()
  expect(localStorage.getItem(historyKey)).not.toContain(question)
})

test('offline imported rules can be shared separately without enabling hub queries', async () => {
  compare.mockRejectedValue(Error('simulation_failed'))
  open()
  click('Set up model')
  configure()
  click('Simulation')
  const imported = { nodes: [{ id: 'private-lamp', type: 'deviceOutput' }] }
  const json = JSON.stringify(imported)
  const file = Object.assign(new File([json], 'private.json'), { text: async () => json })
  fireEvent.change(document.querySelector<HTMLInputElement>('input[type=file]')!, {
    target: { files: [file] },
  })
  await screen.findByRole('heading', { name: 'private.json' })
  click('Discuss')
  click('Send')
  const allow = screen.getByRole('switch', { name: 'Share the attached draft only' })
  expect(allow.getAttribute('aria-checked')).toBe('false')
  expect(stream).not.toHaveBeenCalled()
  fireEvent.click(allow)
  click('Apply')
  expect(stream).not.toHaveBeenCalled()
  click('Send')
  await screen.findByRole('button', { name: 'Manage chat' })
  expect(stream.mock.calls[0][0]).toMatchObject({
    allowReads: false,
    allowDraft: true,
    draft: { example: false, before: imported },
  })
})

test('a provider change clears the old key and keeps reads available while connected', async () => {
  await openConnected()
  click('Set up model')
  configure()
  click('test-model')
  expect(screen.getByLabelText('API key')).toHaveProperty('value', key)
  input('Base URL', 'https://another.invalid/v1')
  expect(screen.getByLabelText('API key')).toHaveProperty('value', '')
  expect(screen.queryByRole('switch')).toBeNull()
  click('Apply')
  input('Message', 'Hello')
  click('Send')
  await screen.findByRole('button', { name: 'Manage chat' })
  expect(stream.mock.calls[0][0]).toMatchObject({
    config: { baseURL: 'https://another.invalid/v1', apiKey: '' },
    allowReads: true,
  })
})

test('a restored assistant can query a connected hub and loses read access when disconnected', async () => {
  localStorage.setItem('sage.assistant.v1', JSON.stringify({ agent: 'codex', model: '' }))
  await openConnected()
  expect(stream).not.toHaveBeenCalled()
  input('Message', 'Which lights are on?')
  click('Send')
  await screen.findByRole('button', { name: 'Which lights are on?' })
  expect(stream.mock.calls[0][0]).toMatchObject({ config: { agent: 'codex' }, allowReads: true })
  await act(async () => {
    document.dispatchEvent(new Event('visibilitychange'))
  })
  expect(status).toHaveBeenCalled()
  input('Message', 'Explain my example')
  click('Send')
  await waitFor(() => expect(stream).toHaveBeenCalledTimes(2))
  expect(stream.mock.calls[1][0].allowReads).toBe(false)
})

test('an incomplete stream restores the prompt and retry succeeds without saving history by default', async () => {
  stream.mockImplementationOnce(async function* () {
    yield { type: 'thinking', content: 'Partial reply' }
    throw Error(key)
  })
  open()
  click('Set up model')
  configure()
  const question = 'Which rule turns off my light?'
  input('Message', question)
  fireEvent.keyDown(screen.getByLabelText('Message'), { key: 'Enter', isComposing: true })
  expect(stream).not.toHaveBeenCalled()
  fireEvent.keyDown(screen.getByLabelText('Message'), { key: 'Enter' })
  await screen.findByRole('alert')
  expect(screen.getByDisplayValue(question)).toBeTruthy()
  expect(document.body.textContent).not.toContain(key)
  expect(screen.queryByText('Partial reply')).toBeNull()
  click('Retry')
  await screen.findByRole('button', { name: question })
  expect(stream.mock.calls[1][0].messages).toEqual([])
  expect(screen.getByText('Mock answer')).toBeTruthy()
  expect(localStorage.getItem(historyKey)).toBeNull()
})

test('a local draft stays editable without granting access to the hub', async () => {
  open()
  click('Set up model')
  configure()
  stream.mockImplementationOnce(async function* (options: ChatOptions) {
    const graph = { nodes: [{ id: 'entry', type: 'onLoad' }] }
    options.onDraft?.({
      example: false,
      created: true,
      title: 'New automation',
      before: graph,
      after: graph,
      scenario: { events: [], untilMs: 60000 },
    })
    yield* reply(options)
  })
  input('Message', 'Create an example')
  click('Send')
  await screen.findByRole('button', { name: 'Create an example' })
  input('Message', 'Change the delay')
  click('Send')
  await waitFor(() => expect(stream).toHaveBeenCalledTimes(2))
  expect(stream.mock.calls[1][0]).toMatchObject({
    allowDraft: true,
    allowReads: false,
    draft: { title: 'New automation' },
  })
})

test('navigate back and stop an in-flight first reply without losing the question', async () => {
  open()
  click('Set up model')
  configure()
  stream.mockImplementationOnce(async function* ({ signal }) {
    yield { type: 'thinking', content: 'First tokens' }
    if (!signal?.aborted)
      await new Promise((resolve) => signal?.addEventListener('abort', resolve, { once: true }))
  })
  input('Message', 'Draft in progress')
  click('Send')
  await screen.findByText('First tokens')
  click('Devices')
  click('Return to chat')
  fireEvent.click(screen.getByTitle('Stop'))
  await screen.findByDisplayValue('Draft in progress')
  expect(screen.queryByText('First tokens')).toBeNull()
})

test('switching model services cannot silently forward an existing transcript', async () => {
  open()
  click('Set up model')
  configure()
  input('Message', 'Earlier question')
  click('Send')
  await screen.findByRole('button', { name: 'Earlier question' })
  click('test-model')
  input('Base URL', 'https://second.invalid/v1')
  click('Apply')
  input('Message', 'Different provider')
  click('Send')
  await screen.findByRole('button', { name: 'Different provider' })
  expect(stream.mock.calls[1][0].messages).toEqual([])
})

test('corrupt rows and malformed drafts do not blank the app or erase adjacent chats', async () => {
  localStorage.setItem(
    historyKey,
    JSON.stringify([
      null,
      {
        id: 'sample',
        name: 'History sample',
        messages: [
          null,
          { role: 'user', content: 'survivor', seq: 1, timestamp: '' },
          { role: 'assistant', content: 'invalid tool', seq: 2, timestamp: '', toolCalls: [null] },
        ],
        candidate: { before: null },
      },
      {
        id: 'other',
        name: 'Other thread',
        messages: [{ role: 'user', content: 'still here', seq: 1, timestamp: '' }],
      },
    ]),
  )
  open(true)
  expect(screen.getByText('survivor')).toBeTruthy()
  expect(screen.getByText('Other thread')).toBeTruthy()
  expect(screen.queryByText('invalid tool')).toBeNull()
})

test('reopening a different provider’s old chat never forwards its contents', async () => {
  open(true)
  click('Set up model')
  configure()
  input('Message', 'Private earlier question')
  click('Send')
  await screen.findByRole('button', { name: 'Private earlier question' })
  click('test-model')
  input('Base URL', 'https://second.invalid/v1')
  click('Apply')
  click('Private earlier question')
  input('Message', 'New question')
  click('Send')
  await waitFor(() => expect(stream).toHaveBeenCalledTimes(2))
  expect(stream.mock.calls[1][0].messages).toEqual([])
  expect(localStorage.getItem(historyKey)).toContain('Private earlier question')
})
