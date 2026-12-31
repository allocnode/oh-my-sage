// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { MobileEditor } from '../src/components/MobileEditor'
import type { Catalog, MobileScene, MobileList } from '../src/lib/mobileScenes'

const manual: MobileScene = {
  id: '9',
  revision: 'old',
  name: 'Movie night',
  enabled: true,
  manual: true,
  triggers: [{ label: 'user.click' }],
  conditions: [],
  actions: [{ device: 'Lamp', label: 'Power', value: true }],
  otherwise: [],
}
const rule: MobileScene = {
  ...manual,
  id: '12',
  name: 'Early bird',
  manual: false,
  triggers: [{ label: 'Morning', time: '07:30' }],
  conditions: [{ label: 'Only at home' }],
  otherwise: [{ label: 'Mute' }],
  actions: [
    { label: 'Notify', title: 'Reminder', text: 'Rise' },
    { label: 'Device action', device: 'Blind' },
    { label: 'Unknown' },
    { label: 'Movie night', target: '9' },
  ],
}
const list: MobileList = {
  home: '1',
  scope: 'test',
  source: 'local',
  homes: [{ id: '1', name: 'Home' }],
  scenes: [manual, rule, { ...manual, id: '99', name: 'Reading' }],
}
const change = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } })
const press = (label: string) => fireEvent.click(screen.getByRole('button', { name: label }))
const submit = () => press('Save to Xiaomi Home')
function open(scene?: MobileScene, copy = false, catalog?: Catalog) {
  const props = {
    t: (_: string, en: string) => en,
    scene,
    copy,
    catalog,
    list,
    close: vi.fn(),
    save: vi.fn(),
    busy: false,
    error: '',
  }
  const { rerender } = render(<MobileEditor {...props} />)
  return {
    ...props,
    update: (patch: Partial<typeof props>) => rerender(<MobileEditor {...props} {...patch} />),
  }
}
afterEach(cleanup)

test('daily notification requires both fields and a valid time before creating', () => {
  const { save } = open()
  press('Daily')
  change('Name', 'Wake up')
  submit()
  press('Add notification')
  change('Title 1', 'Alarm')
  submit()
  change('Message 1', 'Good morning')
  change('Daily time', '')
  submit()
  expect(save).not.toHaveBeenCalled()
  change('Daily time', '07:45')
  fireEvent.click(screen.getByRole('switch', { name: 'Enable after saving' }))
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'create',
    name: 'Wake up',
    enabled: true,
    time: '07:45',
    actions: [{ title: 'Alarm', text: 'Good morning' }],
  })
})
test('manual scene can reuse a device action without changing the source property', () => {
  const { save } = open()
  change('Name', 'Lights out')
  press('Tap to run')
  expect(screen.queryByLabelText('Daily time')).toBeNull()
  press('Lamp')
  press('Power Saved')
  press('Add to automation (1)')
  fireEvent.click(screen.getByRole('switch', { name: 'Power 1' }))
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'create',
    name: 'Lights out',
    enabled: false,
    actions: [{ from: '9', revision: 'old', index: 0, value: false }],
  })
  expect(manual.actions[0].value).toBe(true)
})
test('reuse triggers by revision, without also inheriting conditions or loose actions', () => {
  const { save } = open()
  press('Reuse triggers')
  press('Early bird')
  expect(screen.getByText('Morning · 07:30')).toBeTruthy()
  expect(screen.queryByText('Only at home')).toBeNull()
  press('Run a scene')
  press('Movie night')
  change('Name', 'Trigger the scene')
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'create',
    name: 'Trigger the scene',
    enabled: false,
    triggerFrom: { id: '12', revision: 'old' },
    actions: [{ target: '9' }],
  })
})
test('editing preserves unknown steps, conditions, fallback, original indices and revisions', () => {
  const { save, update } = open(rule)
  expect(screen.getByText('Only at home')).toBeTruthy()
  expect(screen.getByText('Mute')).toBeTruthy()
  submit()
  expect(save).not.toHaveBeenCalled()
  change('Message 1', 'Edited')
  press('Edit action 4')
  press('Reading')
  press('Move down 1')
  press('Move up 2')
  press('Remove action 2')
  change('Daily time', '08:30')
  update({ scene: { ...rule, revision: 'new' }, error: 'Connection interrupted' })
  expect(screen.getByRole('alert').textContent).toBe('Connection interrupted')
  expect(screen.getByDisplayValue('Edited')).toBeTruthy()
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'update',
    id: '12',
    revision: 'old',
    name: 'Early bird',
    time: '08:30',
    actions: [{ index: 0, title: 'Reminder', text: 'Edited' }, { index: 2 }, { index: 3, target: '99' }],
  })
})
test('copy and rename preserve opaque fields by omitting unchanged trigger and action lists', () => {
  const { save, update, close } = open(rule, true)
  change('Name', 'Weekend')
  update({ busy: true })
  fireEvent.keyDown(document, { key: 'Escape' })
  expect(close).not.toHaveBeenCalled()
  update({ busy: false })
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'create',
    name: 'Weekend',
    id: '12',
    revision: 'old',
    enabled: false,
  })
})
test('several triggers are all visible and remain intact during rename', () => {
  const { save } = open({ ...rule, triggers: [...rule.triggers, { label: 'Door opens' }] })
  expect(screen.getByText('Door opens')).toBeTruthy()
  expect(screen.queryByLabelText('Daily time')).toBeNull()
  change('Name', 'New name')
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({ op: 'update', id: '12', revision: 'old', name: 'New name' })
})

test('records only present in the summary keep the available fields visible', () => {
  open({ ...rule, actions: [] })
  expect(screen.getByText(/Only partial details/)).toBeTruthy()
  expect(screen.getByText('Only at home')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Save to Xiaomi Home' })).toBeNull()
})

test('a switch is changed using its original index and removing the last action prevents saving', () => {
  const { save } = open(manual)
  fireEvent.click(screen.getByRole('switch', { name: 'Power 1' }))
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'update',
    id: '9',
    revision: 'old',
    name: 'Movie night',
    actions: [{ index: 0, value: false }],
  })
  press('Remove action 1')
  submit()
  expect(save).toHaveBeenCalledOnce()
})

const spaces = ['Living', 'Dining', 'Guest', 'Study', 'Main']
const catalogue: Catalog = {
  status: 'ok',
  devices: spaces.map((room, i) => ({
    did: String(100 + i),
    name: room + ' AC',
    room,
    model: 'example.air',
    triggers: [
      { id: 'opened', code: 10, name: 'Turned on' },
      { id: 'off', code: 11, name: 'Turned off' },
    ],
    actions: [
      { id: 'start', name: 'Power on', code: 1, field: 'p.2.1', setting: true },
      { id: 'cool', name: 'Cool', code: 2, field: 'p.2.2', setting: 0 },
      { id: 'heat', name: 'Heat', code: 3, field: 'p.2.2', setting: 1 },
      {
        id: 'temp',
        name: 'Temperature',
        code: 4,
        field: 'p.2.4',
        setting: 24,
        range: { min: 16, max: 32, step: 1, unit: 'celsius' },
      },
    ],
  })),
}
const oldRule: MobileScene = {
  ...rule,
  actions: catalogue.devices.flatMap((d) =>
    [true, 1, 26].map((setting, k) => ({
      device: d.name,
      did: d.did,
      setting,
      group: k,
      field: ['p.2.1', 'p.2.2', 'p.2.4'][k],
      code: 0,
      label: 'set_properties',
    })),
  ),
}
test('fifteen MIoT commands become five readable devices. A temperature edit keeps every other index', () => {
  const { save } = open(oldRule, false, catalogue)
  expect(document.querySelectorAll('.step-summary')).toHaveLength(5)
  expect(document.querySelectorAll('.device-tile')).toHaveLength(7) // two old-device fallbacks
  expect(screen.getAllByText('Power on · Heat · 26°C')).toHaveLength(5)
  expect(screen.queryByText(/set_properties/)).toBeNull()
  expect(screen.queryByRole('combobox')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /Living AC Power on/ }))
  press('Edit action 3')
  expect(screen.getByRole('slider')).toHaveProperty('value', '26')
  press('Increase Temperature')
  press('Apply changes')
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'update',
    id: oldRule.id,
    revision: oldRule.revision,
    name: oldRule.name,
    actions: oldRule.actions.map((_, index) =>
      index === 2 ? { index, did: '100', card: 'temp', setting: 27 } : { index },
    ),
  })
})
test('device trigger, room search, exclusive modes and adjustable actions create scoped references only', () => {
  const { save } = open(undefined, false, catalogue)
  change('Name', 'When the study AC starts')
  press('Device event')
  press('Study')
  expect(screen.queryByText('Living AC')).toBeNull()
  press('Study AC Study')
  press('Turned on')
  press('Use trigger')
  change('Search', 'guest')
  press('Guest AC Guest')
  press('Power on')
  press('Cool')
  press('Heat')
  expect(screen.getByRole('button', { name: 'Cool' }).getAttribute('aria-pressed')).toBe('false')
  press('Temperature')
  fireEvent.change(screen.getByRole('slider'), { target: { value: '29' } })
  press('Add to automation (3)')
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'create',
    enabled: false,
    name: 'When the study AC starts',
    triggers: [{ did: '103', card: 'opened' }],
    actions: [
      { did: '102', card: 'start' },
      { did: '102', card: 'heat' },
      { did: '102', card: 'temp', setting: 29 },
    ],
  })
})
test('editing a device trigger cannot replace all the other triggers or send a timer by accident', () => {
  const { save } = open(
    { ...oldRule, triggers: [{ label: 'Door closed' }, { label: 'Window closed' }] },
    false,
    catalogue,
  )
  press('Replace trigger 1')
  press('Guest AC Guest')
  press('Turned off')
  press('Apply changes')
  submit()
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'update',
    id: oldRule.id,
    revision: oldRule.revision,
    name: oldRule.name,
    triggers: [{ did: '102', card: 'off' }, { index: 1 }],
  })
})
test('a delay and a different device split display groups and keep the original order on rename', () => {
  const scene = {
    ...oldRule,
    actions: [
      oldRule.actions[0],
      { ...oldRule.actions[1], delay: 5 },
      oldRule.actions[2],
      oldRule.actions[4],
      oldRule.actions[0],
    ],
  }
  const { save } = open(scene, false, catalogue)
  expect(document.querySelectorAll('.step-card')).toHaveLength(5)
  change('Name', 'Same order')
  submit()
  expect(save).toHaveBeenCalledWith({
    op: 'update',
    name: 'Same order',
    revision: scene.revision,
    id: scene.id,
  })
})
test('an unfinished selection does not mutate a rule, even if the user presses Escape', () => {
  const { save, close } = open(oldRule, false, catalogue)
  press('Guest AC Guest')
  press('Temperature')
  fireEvent.keyDown(document, { key: 'Escape' })
  expect(close).not.toHaveBeenCalled()
  submit()
  expect(save).not.toHaveBeenCalled()
})

test('editing a whole unit preselects all fields and carries untouched opaque commands through', () => {
  const { save } = open(oldRule, false, catalogue)
  press('Edit device actions Study AC')
  expect(screen.getByRole('button', { name: 'Heat' }).getAttribute('aria-pressed')).toBe('true')
  expect(screen.getByRole('slider')).toHaveProperty('value', '26')
  press('Cool')
  press('Decrease Temperature')
  press('Apply changes')
  submit()
  const expected = oldRule.actions.map((_, index) =>
    index === 10
      ? { index, did: '103', card: 'cool' }
      : index === 11
        ? { index, did: '103', card: 'temp', setting: 25 }
        : { index },
  )
  expect(save).toHaveBeenCalledExactlyOnceWith({
    op: 'update',
    id: oldRule.id,
    revision: oldRule.revision,
    name: oldRule.name,
    actions: expected,
  })
})
