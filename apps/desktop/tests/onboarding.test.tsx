// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { App } from '../src/App'
import { assistantKey, setupKey } from '../src/components/Welcome'
import { native } from '../src/lib/native'
import { offline, type Login, type Service } from '../src/lib/model'

vi.mock('../src/lib/native')
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
declare const jsdom: { window: Window }

const api = vi.mocked(native)
const host = '192.168.1.12'
const endpoint = 'http://' + host + ':13790/mcp'
const local: Service = { mode: 'local', connected: false, responsive: true }
const shared: Service = { ...local, mode: 'shared', connected: true, endpoint }
const plan = { project: 'sage-preview', endpoint, pairCode: 'test-invitation' }
const challenge = {
  status: 'pending',
  attempt: 'login-one',
  qr: 'https://account.xiaomi.com/fixture',
  expiresIn: 120,
}
const hub = {
  name: 'Kitchen',
  did: 'hub-one',
  home: 'Flat',
  online: true,
  model: 'test',
  ip: '192.168.1.20',
}
const button = (name: string | RegExp) => screen.getByRole('button', { name })
const click = (name: string | RegExp) => fireEvent.click(button(name))
const input = (name: string, value: string) =>
  fireEvent.change(screen.getByLabelText(name), { target: { value } })
const heading = (name: string) => screen.findByRole('heading', { name })
const signIn = () => heading('Sign in to Xiaomi Home')
const assistant = () => screen.findByRole('button', { name: 'Codex' })

function open(saved?: 'local' | 'nas') {
  if (saved) localStorage.setItem(setupKey, saved)
  return render(<App />)
}

beforeEach(() => {
  vi.resetAllMocks()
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
  vi.stubGlobal('matchMedia', () => ({
    matches: false,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
  }))
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(Error('unexpected network')))
  localStorage.setItem('sage.desktop.preferences.v1', JSON.stringify({ language: 'en' }))
  api.discover.mockResolvedValue({ services: [], hosts: [host] })
  api.setupLocal.mockResolvedValue(local)
  api.startup.mockImplementation(async (enabled) => enabled ?? false)
  api.restore.mockResolvedValue(shared)
  api.pair.mockResolvedValue(shared)
  api.status.mockResolvedValue(offline)
  api.login.mockResolvedValue({ status: 'cancelled' })
  api.xiaomi.mockResolvedValue()
  api.agents.mockResolvedValue({
    cli: true,
    agents: [{ id: 'codex', installed: true, skill: false, callable: true }],
  })
  api.fingerprint.mockResolvedValue({
    algorithm: 'ed25519',
    fingerprint: 'SHA256:fixture',
  })
  api.probe.mockResolvedValue({
    arch: 'amd64',
    docker: '27',
    compose: '2',
    imageReady: true,
    port: 13790,
  })
  api.install.mockResolvedValue(plan)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  expect(fetch).not.toHaveBeenCalled()
  localStorage.clear()
  sessionStorage.clear()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

test('first launch offers locations before asking for credentials and permits offline exploration', async () => {
  open()
  await heading('Where should Oh My Sage run?')
  expect(screen.queryByLabelText(/address|token|key|password/i)).toBeNull()
  expect(api.setupLocal).not.toHaveBeenCalled()
  expect(api.fingerprint).not.toHaveBeenCalled()
  expect(api.login).not.toHaveBeenCalled()
  click('Explore first')
  await screen.findByLabelText('Message')
  expect(localStorage.getItem(setupKey)).toBe('later')
})

test('local setup can defer sign-in and only persists the selected assistant, never read permissions', async () => {
  open()
  await heading('Where should Oh My Sage run?')
  click(/Run locally/)
  await signIn()
  expect(api.setupLocal).toHaveBeenCalledOnce()
  expect(localStorage.getItem(setupKey)).toBe('local')
  fireEvent.click(screen.getByRole('switch', { name: 'Launch at sign-in' }))
  expect(api.startup).toHaveBeenLastCalledWith(true)
  await screen.findByRole('switch', { name: 'Launch at sign-in', checked: true })
  click('Sign in later')
  expect(await assistant()).toHaveProperty('ariaPressed', 'true')
  const allow = screen.getByRole('switch', { name: 'Allow home data queries' })
  expect(allow.getAttribute('aria-checked')).toBe('false')
  fireEvent.click(allow)
  click('Get started')
  await screen.findByLabelText('Message')
  expect(JSON.parse(localStorage.getItem(assistantKey)!)).toEqual({
    agent: 'codex',
    model: '',
  })
  expect(api.login).not.toHaveBeenCalled()
})

test('starting a new connection requires fresh consent even if the assistant was already authorized', async () => {
  localStorage.setItem(setupKey, 'later')
  open()
  click('Set up model')
  await assistant()
  fireEvent.click(screen.getByRole('switch', { name: 'Allow home data queries' }))
  click('Apply')
  click('Connect Xiaomi Home')
  await heading('Where should Oh My Sage run?')
  click(/Run locally/)
  await signIn()
  click('Sign in later')
  await assistant()
  expect(screen.getByRole('switch', { name: 'Allow home data queries' }).getAttribute('aria-checked')).toBe(
    'false',
  )
})

test('an expired QR attempt can switch to SMS, and a cancelled wait cannot select or bind a hub', async () => {
  let finish!: (v: Login) => void
  const stale = new Promise<Login>((resolve) => {
    finish = resolve
  })
  const second = { ...challenge, attempt: 'login-two', qr: challenge.qr + '2' }
  api.login.mockImplementation(async (op, attempt) => {
    if (op === 'cancel') return { status: 'cancelled' }
    if (op === 'wait') return attempt === challenge.attempt ? { status: 'expired' } : stale
    return api.login.mock.calls.some(([action]) => action === 'wait') ? second : challenge
  })
  open('local')
  await signIn()
  click('Scan with Xiaomi Home')
  expect((await screen.findByRole('alert')).textContent).toContain('expired')
  expect(api.xiaomi).not.toHaveBeenCalled()
  click('Sign in by SMS')
  await screen.findByText(/Complete verification/)
  expect(api.xiaomi).toHaveBeenCalledWith(second.qr)
  click('Scan with Xiaomi Home')
  await screen.findByText('Scan with Xiaomi Home and confirm')
  click('Sign in by SMS')
  expect(api.xiaomi).toHaveBeenCalledTimes(2)
  expect(api.login.mock.calls.filter(([op]) => op === 'begin')).toHaveLength(2)
  click('Cancel sign-in')
  expect(api.login).toHaveBeenCalledWith('cancel', second.attempt)
  await act(async () => finish({ status: 'choose', hubs: [hub] }))
  expect(button('Scan with Xiaomi Home')).toBeTruthy()
  expect(api.login.mock.calls.map(([op]) => op)).not.toContain('bind')
})

test('only an explicit confirmation binds the selected online hub, then reconnects and checks status', async () => {
  api.login
    .mockResolvedValueOnce(challenge)
    .mockResolvedValueOnce({
      status: 'choose',
      hubs: [hub, { ...hub, did: 'hub-two', name: 'Bedroom', online: false }],
    })
    .mockResolvedValueOnce({ status: 'bound' })
  api.reopen.mockResolvedValue({ ...local, autoLogin: 'pending' })
  api.status.mockResolvedValue({ ...local, connected: true })
  open('local')
  await signIn()
  click('Scan with Xiaomi Home')
  await heading('Choose your hub')
  expect(button(/Bedroom/)).toHaveProperty('disabled', true)
  expect(button('Connect hub')).toHaveProperty('disabled', true)
  click(/Kitchen/)
  expect(api.login.mock.calls).toEqual([['begin'], ['wait', challenge.attempt]])
  vi.useFakeTimers()
  await act(async () => {
    click('Connect hub')
    await vi.advanceTimersByTimeAsync(3000)
  })
  vi.useRealTimers()
  expect(api.login).toHaveBeenLastCalledWith('bind', challenge.attempt, hub.did)
  expect(api.reopen).toHaveBeenCalledOnce()
  expect(api.status).toHaveBeenCalledOnce()
  await assistant()
})

test('a single available hub is never bound on sign-in alone', async () => {
  api.login.mockResolvedValueOnce(challenge).mockResolvedValueOnce({ status: 'choose', hubs: [hub] })
  open('local')
  await signIn()
  click('Scan with Xiaomi Home')
  await heading('Choose your hub')
  click('Cancel')
  await signIn()
  expect(api.login).toHaveBeenLastCalledWith('cancel', challenge.attempt)
  expect(api.login.mock.calls.map(([op]) => op)).not.toContain('bind')
  expect(api.reopen).not.toHaveBeenCalled()
})

test.each(['local', 'nas'] as const)(
  'a healthy saved %s service restores straight to chat without new credentials',
  async (location) => {
    api.setupLocal.mockResolvedValue({ ...local, connected: true })
    open(location)
    await screen.findByLabelText('Message')
    expect(api.setupLocal).toHaveBeenCalledTimes(location === 'local' ? 1 : 0)
    expect(api.restore).toHaveBeenCalledTimes(location === 'nas' ? 1 : 0)
    expect(api.discover).not.toHaveBeenCalled()
    expect(api.login).not.toHaveBeenCalled()
  },
)

test('failed restoration returns to discovery without exposing the error or silently replacing the saved service', async () => {
  api.restore.mockRejectedValue(Error('credential_store'))
  open('nas')
  await heading('Where should Oh My Sage run?')
  expect(screen.getByRole('alert').textContent).toContain('credential store')
  expect(api.setupLocal).not.toHaveBeenCalled()
  expect(localStorage.getItem(setupKey)).toBe('nas')
})

test('the detected service requires a pairing code, clears it on address change and respects session-only use', async () => {
  api.discover.mockResolvedValue({ services: [endpoint], hosts: [] })
  open()
  await heading('We found an existing service')
  expect(api.pair).not.toHaveBeenCalled()
  click(/Local network/)
  expect(screen.getByLabelText('Computer or NAS address')).toHaveProperty('value', endpoint)
  input('One-time code', 'wrong-target')
  input('Computer or NAS address', host + ':13790')
  expect(screen.getByLabelText('One-time code')).toHaveProperty('value', '')
  input('One-time code', plan.pairCode)
  fireEvent.click(screen.getByRole('switch', { name: 'Save in the system credential store' }))
  click('Connect')
  await assistant()
  expect(api.pair).toHaveBeenCalledWith('http://' + host + ':13790', plan.pairCode)
  expect(api.remember).not.toHaveBeenCalled()
  expect(localStorage.getItem(setupKey)).toBe('later')
  expect(JSON.stringify(localStorage)).not.toContain(plan.pairCode)
})

test('legacy access is opt-in and a locked credential store never falls back to saving secrets in browser storage', async () => {
  api.connect.mockResolvedValue(shared)
  api.remember.mockRejectedValue(Error('credential_store'))
  open()
  await heading('Where should Oh My Sage run?')
  click('Pair an existing installation')
  input('Computer or NAS address', endpoint)
  input('One-time code', plan.pairCode)
  expect(screen.queryByLabelText('Access token')).toBeNull()
  click('Legacy server or access token')
  expect(screen.getByLabelText('Access token')).toHaveProperty('value', '')
  input('Access token', 'fixture-token')
  click('Connect')
  await assistant()
  expect(api.connect).toHaveBeenCalledWith(endpoint, 'fixture-token')
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.remember).toHaveBeenCalledOnce()
  expect(localStorage.getItem(setupKey)).toBe('later')
  expect(JSON.stringify(localStorage) + JSON.stringify(sessionStorage)).not.toMatch(
    /fixture-token|test-invitation/,
  )
})

async function nasSetup() {
  open()
  await heading('Where should Oh My Sage run?')
  click(/Install on NAS/)
  expect(screen.getByLabelText('Local NAS IP')).toHaveProperty('value', host)
}

async function method(name: string) {
  const before = HTMLElement.prototype.scrollIntoView
  HTMLElement.prototype.scrollIntoView = vi.fn()
  try {
    fireEvent.keyDown(screen.getByRole('combobox', { name: 'Method' }), { key: 'ArrowDown' })
    fireEvent.keyDown(await screen.findByRole('option', { name }), { key: 'Enter' })
  } finally {
    if (before) HTMLElement.prototype.scrollIntoView = before
    else Reflect.deleteProperty(HTMLElement.prototype, 'scrollIntoView')
  }
}

test('manual Compose export can be cancelled and waits for a separate confirmation before pairing', async () => {
  const yaml = 'services: {}'
  api.manual.mockResolvedValue({ ...plan, yaml })
  api.compose.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
  await nasSetup()
  await method('Import Compose file')
  expect(screen.queryByLabelText('NAS user with Docker access')).toBeNull()
  click('Save Compose file')
  await screen.findByRole('button', { name: 'Save Compose file' })
  expect(api.manual).toHaveBeenCalledWith(host, 13790)
  expect(api.compose).toHaveBeenCalledWith(yaml)
  expect(api.pair).not.toHaveBeenCalled()
  click('Save Compose file')
  await heading('Pair your new service')
  expect(api.fingerprint).not.toHaveBeenCalled()
  expect(api.probe).not.toHaveBeenCalled()
  expect(api.install).not.toHaveBeenCalled()
  expect(api.pair).not.toHaveBeenCalled()
  click('Pair NAS')
  await assistant()
  expect(api.pair).toHaveBeenCalledWith(endpoint, plan.pairCode)
})

test('key installation verifies the customized SSH port and supplies a key path instead of a password', async () => {
  await nasSetup()
  await method('SSH key')
  input('NAS user with Docker access', 'installer')
  input('SSH port', '2222')
  click('Check connection')
  await heading('Verify this NAS')
  expect(api.fingerprint).toHaveBeenCalledWith(host, 2222)
  expect(screen.queryByLabelText('NAS password')).toBeNull()
  input('Private key path', '/fixture/test_key')
  click('Trust and check')
  await heading('Ready to install')
  expect(api.probe).toHaveBeenCalledWith({
    host,
    user: 'installer',
    port: 2222,
    fingerprint: 'SHA256:fixture',
    keyPath: '/fixture/test_key',
  })
  expect(api.install).not.toHaveBeenCalled()
})

test('a pending saved login resumes with a status check, without prompting for another sign-in', async () => {
  api.restore.mockResolvedValue({ ...shared, connected: false, autoLogin: 'pending' })
  api.status.mockResolvedValue(shared)
  open('nas')
  await heading('Checking the hub')
  click('Check again')
  await assistant()
  expect(api.status).toHaveBeenCalledOnce()
  expect(api.login).not.toHaveBeenCalled()
  expect(api.reopen).not.toHaveBeenCalled()
})

test('NAS installation checks identity before login, requests approval after probing and retries pairing without reinstalling', async () => {
  api.pair.mockRejectedValueOnce(Error('unavailable'))
  await nasSetup()
  input('NAS user with Docker access', 'installer')
  expect(screen.queryByLabelText('NAS password')).toBeNull()
  click('Check connection')
  await heading('Verify this NAS')
  expect(api.fingerprint).toHaveBeenCalledWith(host, 22)
  expect(screen.getByText('SHA256:fixture')).toBeTruthy()
  expect(api.probe).not.toHaveBeenCalled()
  input('NAS password', 'test-only')
  click('Trust and check')
  await heading('Ready to install')
  const target = {
    host,
    user: 'installer',
    port: 22,
    fingerprint: 'SHA256:fixture',
    password: 'test-only',
  }
  expect(api.probe).toHaveBeenCalledWith(target)
  expect(api.install).not.toHaveBeenCalled()
  click('Install and pair')
  await screen.findByRole('alert')
  expect(api.install).toHaveBeenCalledWith(target)
  expect(api.remember).not.toHaveBeenCalled()
  expect(screen.queryByLabelText('NAS password')).toBeNull()
  click('Pair NAS')
  await assistant()
  expect(api.pair.mock.calls).toEqual([
    [endpoint, plan.pairCode],
    [endpoint, plan.pairCode],
  ])
  expect(api.install).toHaveBeenCalledOnce()
  expect(api.remember).toHaveBeenCalledOnce()
  expect(localStorage.getItem(setupKey)).toBe('nas')
  expect(JSON.stringify(localStorage)).not.toMatch(/test-only|test-invitation/)
})

test('host verification failure stops before deploy and going back discards the previous credentials', async () => {
  api.probe.mockRejectedValueOnce(Error('nas_host_key'))
  await nasSetup()
  input('NAS user with Docker access', 'installer')
  click('Check connection')
  await heading('Verify this NAS')
  input('NAS password', 'test-only')
  click('Trust and check')
  expect((await screen.findByRole('alert')).textContent).toContain('host key')
  expect(api.install).not.toHaveBeenCalled()
  click('Back')
  input('Local NAS IP', '192.168.1.15')
  click('Check connection')
  await heading('Verify this NAS')
  expect(api.fingerprint).toHaveBeenLastCalledWith('192.168.1.15', 22)
  expect(screen.getByLabelText('NAS password')).toHaveProperty('value', '')
})
