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
  api.connect.mockResolvedValue(shared)
  api.connectConfigured.mockResolvedValue(shared)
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

test('a saved NAS that is still starting can reconnect without another pairing', async () => {
  api.restore.mockRejectedValueOnce(Error('unavailable'))
  vi.useFakeTimers()
  await act(async () => {
    open('nas')
  })
  expect(screen.getByRole('heading', { name: 'Reconnecting to your NAS' })).toBeTruthy()
  await act(async () => vi.advanceTimersByTimeAsync(6000))
  vi.useRealTimers()
  await screen.findByLabelText('Message')
  expect(api.restore).toHaveBeenCalledTimes(2)
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.login).not.toHaveBeenCalled()
})

test('switching locations cancels retries of an unavailable saved NAS', async () => {
  api.restore.mockRejectedValue(Error('unavailable'))
  vi.useFakeTimers()
  await act(async () => {
    open('nas')
  })
  await act(async () => {
    click('Change location')
  })
  await act(async () => vi.advanceTimersByTimeAsync(60000))
  vi.useRealTimers()
  await heading('Where should Oh My Sage run?')
  expect(api.restore).toHaveBeenCalledOnce()
  expect(api.login).not.toHaveBeenCalled()
})

test('failed restoration returns to discovery without exposing the error or silently replacing the saved service', async () => {
  api.restore.mockRejectedValue(Error('credential_store'))
  open('nas')
  await heading('Where should Oh My Sage run?')
  expect(screen.getByRole('alert').textContent).toContain('credential store')
  expect(api.setupLocal).not.toHaveBeenCalled()
  expect(localStorage.getItem(setupKey)).toBe('nas')
})

const addressLabel = 'Computer or NAS address'
const access = 'Access password'
const secret = 'fixture-password'
const address = () => screen.getByLabelText(addressLabel)
function useCode() {
  fireEvent.click(screen.getByText('Advanced options'))
  click('Use a one-time code')
}
async function manual() {
  open()
  await heading('Where should Oh My Sage run?')
  click('Connect manually')
}

test('the only discovered service prefills the complete address and defaults to a masked password', async () => {
  api.discover.mockResolvedValue({ services: [endpoint], hosts: [] })
  open()
  await heading('Available services')
  expect(api.connect).not.toHaveBeenCalled()
  click(/Local network/)
  expect(address()).toHaveProperty('value', endpoint)
  expect(screen.queryByLabelText('One-time code')).toBeNull()
  input(access, secret)
  expect(screen.getByLabelText(access)).toHaveProperty('type', 'password')
  click('Show access password')
  expect(screen.getByLabelText(access)).toHaveProperty('type', 'text')
  click('Hide access password')
  expect(screen.getByLabelText(access)).toHaveProperty('type', 'password')
  fireEvent.click(screen.getByRole('switch', { name: 'Remember password' }))
  click('Connect')
  await assistant()
  expect(api.connect).toHaveBeenCalledWith(endpoint, secret)
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.remember).not.toHaveBeenCalled()
  expect(localStorage.getItem(setupKey)).toBe('later')
  expect(JSON.stringify(localStorage) + JSON.stringify(sessionStorage)).not.toContain(secret)
})

test.each([access, 'One-time code'])(
  '%s survives every address edit and a failed connection without auto-submitting',
  async (label) => {
    await manual()
    if (label !== access) useCode()
    const action = label === access ? api.connect : api.pair
    action.mockRejectedValueOnce(Error('unavailable'))
    input(label, secret)
    for (const text of ['1', host, host.slice(0, -1) + '7', 'https://example.invalid:8443/mcp', host]) {
      input(addressLabel, text)
      expect(screen.getByLabelText(label)).toHaveProperty('value', secret)
    }
    expect(action).not.toHaveBeenCalled()
    click('Connect')
    expect((await screen.findByRole('alert')).textContent).toContain('network')
    expect(action).toHaveBeenCalledWith('http://' + host + ':3790', secret)
    input(addressLabel, host + ':13790')
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.getByLabelText(label)).toHaveProperty('value', secret)
    expect(action).toHaveBeenCalledOnce()
    click('Connect')
    await assistant()
    expect(action).toHaveBeenLastCalledWith('http://' + host + ':13790', secret)
    expect(api.remember).toHaveBeenCalledOnce()
  },
)

test('access errors are specific and cleared on edits and mode switches, with separate hidden drafts', async () => {
  api.connect.mockRejectedValueOnce(Error('invalid_password')).mockRejectedValueOnce(Error('password_locked'))
  api.pair.mockRejectedValueOnce(Error('pair_rejected')).mockRejectedValueOnce('setup_unsupported')
  await manual()
  input(addressLabel, endpoint)
  input(access, 'wrong-password')
  click('Connect')
  expect((await screen.findByRole('alert')).textContent).toContain('Incorrect access password')
  input(access, secret)
  expect(screen.queryByRole('alert')).toBeNull()
  click('Connect')
  expect((await screen.findByRole('alert')).textContent).toContain('Too many attempts')
  click('Show access password')
  useCode()
  expect(screen.queryByRole('alert')).toBeNull()
  expect(screen.getByLabelText('One-time code')).toHaveProperty('value', '')
  input('One-time code', plan.pairCode)
  click('Connect')
  expect((await screen.findByRole('alert')).textContent).toContain('rejected the pairing code')
  expect(api.pair).toHaveBeenCalledWith(endpoint, plan.pairCode)
  click('Connect')
  expect((await screen.findByRole('alert')).textContent).toContain('does not support pairing')
  click('Use access password')
  expect(screen.queryByRole('alert')).toBeNull()
  expect(screen.getByLabelText(access)).toHaveProperty('value', secret)
  expect(screen.getByLabelText(access)).toHaveProperty('type', 'password')
  expect(api.connect).toHaveBeenCalledTimes(2)
  expect(api.remember).not.toHaveBeenCalled()
})

test('legacy bearer uses the password field, preserves HTTPS and never falls back to browser storage', async () => {
  api.remember.mockRejectedValue(Error('credential_store'))
  await manual()
  const url = 'https://example.invalid:8443/mcp'
  input(addressLabel, url)
  input(access, 'fixture-token')
  click('Connect')
  await assistant()
  expect(api.connect).toHaveBeenCalledWith(url, 'fixture-token')
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.remember).toHaveBeenCalledOnce()
  expect(localStorage.getItem(setupKey)).toBe('later')
  expect(JSON.stringify(localStorage) + JSON.stringify(sessionStorage)).not.toContain('fixture-token')
})

test('a local loopback endpoint permits a blank password', async () => {
  await manual()
  input(addressLabel, '127.0.0.1')
  click('Connect')
  await assistant()
  expect(api.connect).toHaveBeenCalledWith('http://127.0.0.1:3790', '')
})

const alternate = 'https://example.invalid/mcp'
const configured = { endpoint, source: 'Codex', canConnect: true }
test('discovery prefers a configured service, offers direct connection only by explicit selection, and hides duplicate LAN matches', async () => {
  api.discover.mockResolvedValue({ services: [alternate, endpoint], hosts: [], configured: [configured] })
  open()
  await heading('Available services')
  expect(screen.getAllByText(endpoint)).toHaveLength(1)
  expect(screen.getAllByRole('button', { name: /From Codex|Local network/ })[0].textContent).toContain(
    endpoint,
  )
  expect(api.connectConfigured).not.toHaveBeenCalled()
  click(/From Codex.*Connect directly/)
  await assistant()
  expect(api.connectConfigured).toHaveBeenCalledWith(endpoint, 'Codex')
  expect(api.remember).not.toHaveBeenCalled()
  expect(api.connect).not.toHaveBeenCalled()
  expect(api.pair).not.toHaveBeenCalled()
})

test('stale configuration permits manual recovery without copying a secret into the form or sending it to another server', async () => {
  api.connectConfigured.mockRejectedValue(Error('configured_unavailable'))
  api.discover.mockResolvedValue({ services: [alternate], hosts: [], configured: [configured] })
  open()
  await heading('Available services')
  click(/From Codex/)
  expect((await screen.findByRole('alert')).textContent).toContain('configuration changed')
  click('Use another service')
  expect(address()).toHaveProperty('value', endpoint)
  expect(screen.getByLabelText(access)).toHaveProperty('value', '')
  input(addressLabel, alternate)
  input(access, secret)
  click('Connect')
  await assistant()
  expect(api.connectConfigured).toHaveBeenCalledOnce()
  expect(api.connect).toHaveBeenCalledWith(alternate, secret)
})

test('multiple services stay selectable and a configuration without credentials requires manual input', async () => {
  api.discover.mockResolvedValue({
    services: [endpoint, alternate],
    hosts: [],
    configured: [configured, { endpoint: alternate, source: 'OpenCode', canConnect: false }],
  })
  open()
  await heading('Available services')
  click('Use another service')
  expect(address()).toHaveProperty('value', '')
  click('Back')
  click(/From OpenCode/)
  expect(address()).toHaveProperty('value', alternate)
  expect(api.connectConfigured).not.toHaveBeenCalled()
  expect(api.connect).not.toHaveBeenCalled()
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
  click('Continue to password setup')
  await heading('Set an access password')
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.remember).not.toHaveBeenCalled()
  for (const invalid of ['1234567', ' ' + secret, secret + ' ', 'a'.repeat(129)]) {
    input(access, invalid)
    input('Confirm access password', invalid)
    click('Set password and continue')
    expect((await screen.findByRole('alert')).textContent).toContain('8 to 128')
  }
  input(access, secret)
  click('Set password and continue')
  expect((await screen.findByRole('alert')).textContent).toContain('do not match')
  expect(api.pair).not.toHaveBeenCalled()
  expect(api.compose).toHaveBeenLastCalledWith(yaml)
  input('Confirm access password', secret)
  expect(screen.queryByRole('alert')).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Remember password' }))
  click('Set password and continue')
  await assistant()
  expect(api.pair).toHaveBeenCalledWith(endpoint, plan.pairCode, secret)
  expect(api.remember).not.toHaveBeenCalled()
  expect(JSON.stringify(localStorage) + JSON.stringify(sessionStorage)).not.toContain(secret)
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

test('temporary service loss resumes checking without prompting for Xiaomi credentials', async () => {
  api.restore.mockResolvedValue({ ...shared, connected: false, autoLogin: 'pending' })
  api.status.mockRejectedValueOnce(Error('unavailable')).mockResolvedValue(shared)
  vi.useFakeTimers()
  await act(async () => {
    open('nas')
  })
  await act(async () => vi.advanceTimersByTimeAsync(6000))
  expect(api.status).toHaveBeenCalledOnce()
  await act(async () => vi.advanceTimersByTimeAsync(16000))
  vi.useRealTimers()
  await assistant()
  expect(api.status).toHaveBeenCalledTimes(2)
  expect(api.login).not.toHaveBeenCalled()
  expect(api.reopen).not.toHaveBeenCalled()
})

test.each(['stopped', 'paused'])('a %s login stops checking and leaves login to the user', async (state) => {
  api.restore.mockResolvedValue({ ...shared, connected: false, autoLogin: 'pending' })
  api.status.mockResolvedValue({ ...shared, connected: false, autoLogin: state })
  vi.useFakeTimers()
  await act(async () => {
    open('nas')
  })
  await act(async () => vi.advanceTimersByTimeAsync(6000))
  await act(async () => vi.advanceTimersByTimeAsync(15000))
  vi.useRealTimers()
  await signIn()
  expect(api.status).toHaveBeenCalledOnce()
  expect(api.login).not.toHaveBeenCalled()
})

test('a slow hub can finish after the initial connection check times out', async () => {
  const waiting = { ...shared, connected: false, autoLogin: 'pending' }
  api.restore.mockResolvedValue(waiting)
  api.status.mockResolvedValue(waiting)
  open('nas')
  await heading('Checking the hub')
  vi.useFakeTimers()
  await act(async () => {
    click('Check again')
    await vi.advanceTimersByTimeAsync(16000)
  })
  expect(api.status).toHaveBeenCalledTimes(12)
  api.status.mockResolvedValue(shared)
  await act(async () => vi.advanceTimersByTimeAsync(6000))
  vi.useRealTimers()
  await assistant()
  expect(api.login).not.toHaveBeenCalled()
})

test('a saved NAS recovers in the main window and a later disconnect cancels in-flight checks', async () => {
  const ready = { ...shared, autoLogin: 'active' }
  api.restore.mockResolvedValue(ready)
  api.status.mockRejectedValueOnce(Error('unavailable')).mockResolvedValue({ ...ready })
  api.disconnect.mockResolvedValue(offline)
  let finish!: (s: Service) => void
  vi.useFakeTimers()
  await act(async () => {
    open('nas')
  })
  await act(async () => vi.advanceTimersByTimeAsync(60000))
  expect(button('Connection lost')).toBeTruthy()
  await act(async () => vi.advanceTimersByTimeAsync(15000))
  click('Home · Connected')
  api.status.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve
    }),
  )
  await act(async () => vi.advanceTimersByTimeAsync(60000))
  await act(async () => {
    click('Disconnect')
  })
  await act(async () => {
    finish(ready)
  })
  await act(async () => vi.advanceTimersByTimeAsync(60000))
  vi.useRealTimers()
  expect(button('Start setup')).toBeTruthy()
  expect(api.status).toHaveBeenCalledTimes(3)
  expect(api.restore).toHaveBeenCalledOnce()
  expect(api.login).not.toHaveBeenCalled()
})

test('NAS checks identity before login and can use the password after a lost reply without reinstalling or pairing again', async () => {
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
  click('Install service')
  await heading('Set an access password')
  expect(api.install).toHaveBeenCalledWith(target)
  expect(api.remember).not.toHaveBeenCalled()
  expect(screen.queryByLabelText('NAS password')).toBeNull()
  expect(api.pair).not.toHaveBeenCalled()
  input(access, secret)
  input('Confirm access password', secret)
  click('Set password and continue')
  expect((await screen.findByRole('alert')).textContent).toContain('network')
  expect(api.remember).not.toHaveBeenCalled()
  expect(api.login).not.toHaveBeenCalled()
  click(/reconnect with this password/)
  await assistant()
  expect(api.pair.mock.calls).toEqual([[endpoint, plan.pairCode, secret]])
  expect(api.connect.mock.calls).toEqual([[endpoint, secret]])
  expect(api.install).toHaveBeenCalledOnce()
  expect(api.remember).toHaveBeenCalledOnce()
  expect(localStorage.getItem(setupKey)).toBe('nas')
  expect(JSON.stringify(localStorage)).not.toMatch(/test-only|test-invitation|fixture-password/)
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
