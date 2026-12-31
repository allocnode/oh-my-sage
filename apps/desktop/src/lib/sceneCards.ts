import type { Text } from './model'
import type {
  Catalog,
  Choice,
  DeviceCard,
  MobileEdit,
  MobileList,
  MobileScene,
  MobileStep,
  SceneDevice,
} from './mobileScenes'

export type Action = NonNullable<MobileEdit['actions']>[number]
export type StepRow = {
  key: number
  step: MobileStep
  index?: number
  source?: MobileScene
  choice?: Choice
}
export type CardOption = DeviceCard & { reuse?: Omit<StepRow, 'key'> }
export type SceneItem = Omit<SceneDevice, 'actions'> & { actions: CardOption[] }
export type SceneIndex = Map<string, SceneItem>

const machineName = /^(?:[a-z_][\w]*[._:][\w.:-]+|action|device|user|timer|—)$/i

export function unitLabel(unit?: string) {
  const known: Record<string, string> = {
    celsius: '°C',
    percentage: '%',
    percent: '%',
    kelvin: ' K',
    fahrenheit: '°F',
    second: ' s',
    seconds: ' s',
    minute: ' min',
    minutes: ' min',
    hour: ' h',
    hours: ' h',
    lux: ' lx',
    watt: ' W',
    'no-unit': '',
  }
  return unit ? (known[unit.toLowerCase()] ?? unit) : ''
}

export function shownSetting(card: DeviceCard, value?: number | boolean | null) {
  const n = typeof value === 'number' ? value : card.setting
  return card.range && typeof n === 'number' ? String(n) + unitLabel(card.range.unit) : ''
}

// A code can be absent (esp. old automations). Match the actual property AND
// its value, otherwise identical MIoT commands could all look like "Power on".
export function matchCard(step: MobileStep, cards: DeviceCard[]) {
  if (step.code && Number(step.code)) {
    const matches = cards.filter(
      (c) => Number(step.code) === c.code && (!c.operator || c.operator === step.operator),
    )
    if (matches.length === 1) return matches[0]
  }
  if (!step.field) return
  const matches = cards.filter(
    (c) =>
      c.field === step.field &&
      (c.range ? typeof step.setting === 'number' : c.setting != null && c.setting === step.setting),
  )
  return matches.length === 1 ? matches[0] : undefined
}

// Keep names invented by the household unchanged. Translate only the fixed
// labels supplied by the mainland catalogue that we can identify exactly.
const localized: Record<string, string> = {
  打开空调: 'Turn on',
  关闭空调: 'Turn off',
  空调打开: 'AC turns on',
  空调关闭: 'AC turns off',
  低风: 'Low',
  中风: 'Medium',
  高风: 'High',
  制冷: 'Cool',
  制热: 'Heat',
  送风: 'Fan',
  除湿: 'Dry',
  温度: 'Temperature',
  亮度: 'Brightness',
  色温: 'Color temperature',
  开灯: 'Turn on',
  关灯: 'Turn off',
  开关切换: 'Toggle',
  日常模式: 'Everyday',
  休闲模式: 'Relax',
  适阅模式: 'Read',
  夜灯模式: 'Night light',
  '亮度+': 'Brighter',
  '亮度-': 'Dimmer',
  '色温+': 'Cooler',
  '色温-': 'Warmer',
  开: 'On',
  关: 'Off',
  打开: 'Turn on',
  关闭: 'Turn off',
  '开/关': 'Toggle',
  暂停: 'Pause',
  温度高于: 'Temperature above',
  温度低于: 'Temperature below',
  湿度高于: 'Humidity above',
  湿度低于: 'Humidity below',
  温度升高到: 'Temperature rises to',
  温度降低到: 'Temperature drops to',
  湿度升高到: 'Humidity rises to',
  湿度降低到: 'Humidity drops to',
  电量降低到: 'Battery drops to',
}
export function cardTitle(card: DeviceCard, t: Text) {
  const name = card.name
    .replace(/^(设定指定|设置指定|设定|设置)(温度|湿度)$/u, '$2')
    .replace(/^打开(制冷|制热|送风|除湿|低风|中风|高风)$/u, '$1')
    .replace(/^(亮度|色温)调节$/u, '$1')
  const translated = t(name, Object.hasOwn(localized, name) ? localized[name] : name)
  if (!card.operator) return translated
  const op =
    card.operator === '<'
      ? t('低于', ' below ')
      : card.operator === '>'
        ? t('高于', ' above ')
        : t('等于', ' equals ')
  // The app sometimes includes the comparison in the localized name.
  return /高于|低于|升高到|降低到|大于|小于|等于|超过|低至|above|below|equal/i.test(name)
    ? translated
    : translated + op
}
export function cardLabel(card: DeviceCard, setting: MobileStep['setting'], t: Text) {
  const name = cardTitle(card, t)
  const shown = shownSetting(card, setting)
  if (!shown) return name
  return /^(温度|temperature)$/i.test(name) ? shown : name + ' ' + shown
}

export function stepLabel(step: MobileStep, items: SceneIndex, t: Text, trigger = false) {
  const device = step.did && items.get(step.did)
  const card = device && matchCard(step, trigger ? device.triggers : device.actions.filter((c) => !c.reuse))
  if (trigger && device && step.bounds) {
    const [min, max] = step.bounds
    const matched = device.triggers.filter(
      (c) =>
        c.code === Number(step.code) &&
        c.range &&
        ((c.operator === '<' && c.range.min === min) || (c.operator === '>' && c.range.max === max)),
    )
    if (matched.length === 1) return cardLabel(matched[0], matched[0].operator === '<' ? max : min, t)
  }
  if (card && (!card.range || step.setting != null)) return cardLabel(card, step.setting, t)
  const name = step.label && !machineName.test(step.label) ? step.label : ''
  if (step.time) return [name, step.time].filter(Boolean).join(' · ')
  if (step.title) return step.title
  if (step.label === 'user.click') return t('手动执行', 'Tap to run')
  if (name) return name
  if (typeof step.value === 'boolean') return step.value ? t('打开', 'On') : t('关闭', 'Off')
  if (typeof step.setting === 'number') return t('设为 ', 'Set to ') + step.setting
  return trigger ? t('设备状态变化', 'Device event') : t('设备动作', 'Device action')
}

export function deviceKey(step: MobileStep) {
  return step.did || (step.device ? 'name:' + step.device : '')
}

export function buildIndex(list: MobileList, catalog: Catalog | undefined, t: Text) {
  const items: SceneIndex = new Map()
  for (const device of catalog?.devices ?? []) {
    items.set(device.did, { ...device, actions: [...device.actions] })
  }
  // Older services may supply scenes without a catalogue. Offer distinct
  // existing device choices under their device, never as a flat rule list.
  const saved = new Set<string>()
  for (const source of list.scenes) {
    source.actions.forEach((step, index) => {
      const did = deviceKey(step)
      if (!did || !step.device) return
      let item = items.get(did)
      if (!item) {
        item = { did, name: step.device, room: '', model: step.model ?? '', actions: [], triggers: [] }
        items.set(did, item)
      }
      if (
        matchCard(
          step,
          item.actions.filter((c) => !c.reuse),
        )
      )
        return
      const name = stepLabel(step, items, t)
      const key = JSON.stringify([
        did,
        step.code,
        step.field,
        step.value,
        step.setting,
        name,
        step.delay ?? 0,
      ])
      if (saved.has(key)) return
      saved.add(key)
      item.actions.push({
        id: 'reuse-' + source.id + '-' + index,
        code: 0,
        name,
        field: step.field,
        reuse: { source, index, step },
      })
    })
  }
  return items
}

export function rowFor(device: SceneItem, card: CardOption, value?: number): Omit<StepRow, 'key'> {
  if (card.reuse) return card.reuse
  const setting = card.range ? value : undefined
  return {
    choice: { did: device.did, card: card.id, ...(setting != null && { setting }) },
    step: {
      did: device.did,
      model: device.model,
      device: device.name,
      label: card.name,
      code: card.code,
      field: card.field,
      operator: card.operator,
      setting: setting ?? card.setting,
    },
  }
}

export function action({ step, index, source, choice }: StepRow, original?: MobileStep[]): Action {
  if (choice) return index == null ? choice : { ...choice, index }
  const notification = () => ({ title: step.title?.trim() ?? '', text: step.text?.trim() ?? '' })
  if (index == null) return step.target ? { target: step.target } : notification()
  const before = (source?.actions ?? original)?.[index]
  const value = step.value !== before?.value ? { value: step.value } : {}
  if (source) return { from: source.id, revision: source.revision, index, ...value }
  if (step.target !== undefined && step.target !== before?.target) return { index, target: step.target }
  if (step.text !== undefined && (step.text !== before?.text || step.title !== before?.title))
    return { index, ...notification() }
  return { index, ...value }
}

export const makeRows = (steps: MobileStep[] = []) =>
  steps.map((step, index): StepRow => ({ key: index, index, step }))

export function deviceCount(groups: { did: string }[], t: Text) {
  if (!groups.length || !groups.every((g) => g.did)) return ''
  const count = new Set(groups.map((g) => g.did)).size
  return count + t(' 台设备', count === 1 ? ' device' : ' devices')
}

// Group adjacent commands for the same device for display only. Never move
// a command past another device, a delay, a scene call, or a notification.
export function groupSteps(rows: StepRow[]) {
  const groups: { start: number; rows: StepRow[]; did: string }[] = []
  rows.forEach((row, i) => {
    const did = deviceKey(row.step)
    const last = groups.at(-1)
    if (did && last?.did === did && !row.step.delay && !last.rows[0].step.delay) last.rows.push(row)
    else groups.push({ start: i, rows: [row], did })
  })
  return groups
}
