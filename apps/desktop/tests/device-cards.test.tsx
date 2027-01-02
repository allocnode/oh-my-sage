// @vitest-environment jsdom
import { cleanup, render, screen, fireEvent } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { DeviceCards } from '../src/components/DeviceCards'
import { LocalStatus } from '../src/components/Home'
import { native } from '../src/lib/native'
vi.mock('../src/lib/native')
const t = (_: string, en: string) => en
afterEach(cleanup)
test('cards use editor evidence and separate direct-only grants', async () => {
  vi.mocked(native.devices).mockResolvedValue({
    devices: [{ did: 'lamp', name: 'Lamp' }],
  })
  const item = { siid: 2, piid: 1, desc: 'Power', cards: ['deviceOutput'] }
  vi.mocked(native.device).mockResolvedValue({
    devices: [
      {
        evidence: {
          items: [item, { siid: 2, piid: 3, desc: 'Dim', cards: [] }],
        },
      },
    ],
  })
  vi.mocked(native.read).mockResolvedValue({
    devices: [{ did: 'lamp', properties: [{ siid: 2, piid: 3, allowed: true }] }],
  })
  const add = vi.fn()
  render(<DeviceCards graph="" insertPreset={vi.fn()} t={t} add={add} close={vi.fn()} />)
  fireEvent.click(await screen.findByText('Lamp'))
  await screen.findByText('Local control in Devices')
  fireEvent.click(screen.getByText('Action'))
  expect(add).toHaveBeenCalledWith('lamp', 'deviceOutput', item)
  expect(native.confirm).not.toHaveBeenCalled()
})
test('VRF availability is independent of MIPS and renewal status', () => {
  render(
    <LocalStatus
      t={t}
      data={{
        hubConnected: false,
        vrfTransport: 'native_miio',
        nativeHub: { renewal: 'renewal_failed', renewalProvider: 'direct' },
      }}
    />,
  )
  expect(screen.getByText('Disconnected')).toBeTruthy()
  expect(screen.getByText(/Direct issuer.*retry scheduled/)).toBeTruthy()
  expect(screen.getByText(/Direct VRF/)).toBeTruthy()
})

test('only the selected graph can add a pre-bound AC card without controlling a device', async () => {
  vi.mocked(native.devices).mockResolvedValue({ devices: [],
    automation: {
      mode: 'execute',
      rules: [
        { graph: 'a', variable: 'run', preset: 'night' },
        { graph: 'b', variable: 'wrong', preset: 'night' },
      ],
      presets: [
        {
          id: 'night',
          ready: true,
          actions: [
            { device: 'Bedroom', property: 'mode', value: 0 },
            { device: 'Bedroom', property: 'temperature', value: 26 },
          ],
        },
      ],
    },
  })
  const insert = vi.fn()
  render(<DeviceCards graph="a" insertPreset={insert} t={t} close={vi.fn()} add={vi.fn()} />)
  fireEvent.click(await screen.findByText('Bedroom · Cool · 26 °C'))
  expect(insert).toHaveBeenCalledWith('run', 'Bedroom · Cool · 26 °C')
  expect(native.confirm).not.toHaveBeenCalled()
})
