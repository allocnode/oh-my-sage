// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { App } from '../src/App'
import { native } from '../src/lib/native'
import { preference, preferences } from '../src/lib/preferences'
import { useUpdates } from '../src/lib/useUpdates'
import { renderHook } from '@testing-library/react'

vi.mock('../src/lib/native')
declare const jsdom: { window: Window }
const api = vi.mocked(native)
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const tab = (name: string) => fireEvent.mouseDown(screen.getByRole('tab', { name }), { button: 0 })
const toggle = (name: string) => screen.getByRole('switch', { name })
const latest = { version: '1.0.0', available: true, canInstall: true, staged: false }
function open() {
  render(<App />)
  click('Settings')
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
  vi.stubGlobal('matchMedia', (media: string) => ({
    media,
    matches: false,
    addEventListener() {},
    removeEventListener() {},
  }))
  localStorage.setItem('sage.setup.v1', 'later')
  localStorage.setItem(preference, JSON.stringify({ language: 'en', theme: 'light' }))
  api.startup.mockImplementation(async (enabled) => enabled ?? false)
  api.silentStart.mockImplementation(async (enabled) => enabled ?? false)
  api.updateSupported.mockResolvedValue(true)
  api.checkUpdate.mockResolvedValue(latest)
  api.installUpdate.mockResolvedValue()
  api.cancelUpdate.mockResolvedValue()
})
afterEach(() => {
  cleanup()
  localStorage.clear()
  sessionStorage.clear()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.documentElement.className = ''
})

test('startup is independent of a hub connection. Silent launch follows successful OS registration', async () => {
  open()
  expect(screen.getAllByRole('tab')).toHaveLength(4)
  expect(toggle('Start in the tray')).toHaveProperty('disabled', true)
  await waitFor(() => expect(toggle('Launch at sign-in')).toHaveProperty('disabled', false))
  fireEvent.click(toggle('Launch at sign-in'))
  await waitFor(() => expect(toggle('Start in the tray')).toHaveProperty('disabled', false))
  fireEvent.click(toggle('Start in the tray'))
  await screen.findByRole('switch', { name: 'Start in the tray', checked: true })
  expect(api.startup).toHaveBeenLastCalledWith(true)
  expect(api.silentStart).toHaveBeenLastCalledWith(true)
  expect(api.checkUpdate).not.toHaveBeenCalled()
})

test('a failed OS startup write keeps the real setting', async () => {
  open()
  await waitFor(() => expect(toggle('Launch at sign-in')).toHaveProperty('disabled', false))
  api.startup.mockRejectedValueOnce('startup_failed')
  fireEvent.click(toggle('Launch at sign-in'))
  await waitFor(() => expect(toggle('Launch at sign-in')).toHaveProperty('disabled', false))
  expect(toggle('Launch at sign-in').getAttribute('aria-checked')).toBe('false')
  expect(toggle('Start in the tray')).toHaveProperty('disabled', true)
})

test('Ctrl+, opens the same settings. Theme and motion change immediately and survive reopening', async () => {
  render(<App />)
  fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  tab('Appearance')
  click('Dark')
  expect(document.documentElement.classList.contains('dark')).toBe(true)
  fireEvent.click(toggle('Reduce motion'))
  expect(preferences()).toMatchObject({ quietMotion: true, theme: 'dark', language: 'en', autoUpdate: false })
  click('Close settings')
  click('Settings')
  tab('Appearance')
  expect(screen.getByRole('button', { name: 'Dark', pressed: true })).toBeTruthy()
  click('System')
  expect(preferences().theme).toBe('auto')
})
test('start page works after relaunch, corrupt preferences fall back to system defaults', () => {
  localStorage.setItem(preference, JSON.stringify({ language: 'en', startPage: 'rules' }))
  render(<App />)
  expect(screen.getByRole('tab', { name: 'Geek mode' })).toBeTruthy()
  localStorage.setItem(preference, '{')
  expect(preferences()).toMatchObject({
    theme: 'auto',
    language: 'auto',
    startPage: 'chat',
    autoUpdate: false,
  })
})
test('manual check retries after failure and only updates on an explicit click', async () => {
  api.checkUpdate.mockRejectedValueOnce('update_network')
  open()
  tab('Software updates')
  click('Check for updates')
  await screen.findByText(/GitHub is unreachable/)
  click('Check for updates')
  await screen.findByText(/Version available 1.0.0/)
  expect(api.installUpdate).not.toHaveBeenCalled()
  await act(async () => click('Install and restart'))
  expect(api.installUpdate).toHaveBeenCalledWith('1.0.0', true)
})
test('portable builds link to the Release, never run an installer in place', async () => {
  api.updateSupported.mockResolvedValue(false)
  api.checkUpdate.mockResolvedValue({ ...latest, canInstall: false })
  open()
  tab('Software updates')
  click('Check for updates')
  await screen.findByRole('button', { name: 'Download' })
  await act(async () => click('Download'))
  expect(api.openReleases).toHaveBeenCalledOnce()
  expect(api.installUpdate).not.toHaveBeenCalled()
})
test('an automatic download is queued for exit and can be canceled', async () => {
  vi.useFakeTimers()
  const { result, rerender } = renderHook((enabled: boolean) => useUpdates(enabled, (_, en) => en), {
    initialProps: false,
  })
  await act(() => vi.advanceTimersByTimeAsync(2000))
  expect(api.checkUpdate).not.toHaveBeenCalled()
  rerender(true)
  await act(() => vi.advanceTimersByTimeAsync(2000))
  expect(api.installUpdate).toHaveBeenCalledWith(latest.version, false)
  expect(result.current.info?.staged).toBe(true)
  await act(async () => {
    await result.current.run('cancel')
  })
  rerender(false)
  await act(() => vi.advanceTimersByTimeAsync(86400001))
  expect(api.checkUpdate).toHaveBeenCalledOnce()
  expect(api.cancelUpdate).toHaveBeenCalledOnce()
  expect(result.current.info?.staged).toBe(false)
})
