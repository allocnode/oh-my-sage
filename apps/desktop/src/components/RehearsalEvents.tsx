import { useState } from 'react'
import { ArrowLeft, ChevronRight, Plus, Trash2 } from 'lucide-react'
import { rows, text } from '@/lib/home'
import { type Card, type Event, type Graph, type Scenario, clock } from '@/lib/model'
import { eventSample, fixedValue, targetValues, type Input as Field, type Scalar } from '@/lib/rehearsal'
import {
  argumentSpec,
  cardName,
  deviceName,
  eventName,
  fieldName,
  duration,
  type Labels,
} from '@/lib/rehearsalText'
import { DeviceGrid } from './DeviceGrid'
import { Sheet } from './Fields'
import { SpanInput, ValueControl } from './RehearsalFields'
import { Button } from './ui/button'
import { Switch } from './ui/switch'

type Props = { c: Labels; g: Graph; s: Scenario; change: (s: Scenario) => void }
type Choice = { item: Field } | { node: Card; direct?: boolean }
const title = (choice: Choice, c: Labels) =>
  'item' in choice ? fieldName(choice.item, c) : cardName(choice.node, c)
function eventOf(choice: Choice, at: number, values: Record<string, Scalar | undefined>): Event | undefined {
  if ('item' in choice) {
    const value = values[choice.item.key]
    return value === undefined ? undefined : { at, ...choice.item.address, value }
  }
  if (choice.direct) return { at, node: choice.node.id }
  return eventSample(choice.node.props ?? {}, at, values)
}
function Compose({ s, c, g, change, close }: { close: () => void } & Props) {
  const { t, snap, inputs } = c
  const [did, device] = useState('')
  const [pick, select] = useState<Choice>()
  const [at, time] = useState(Math.min(10000, s.untilMs))
  const [repeat, again] = useState(false)
  const [gap, interval] = useState(3000)
  const [values, set] = useState<Record<string, Scalar | undefined>>({})
  const fields = [...inputs.values()].filter((i) => i.read && i.kind !== 'register')
  const events = g.nodes.filter((n) => ['deviceInput', 'deviceInputSetVar'].includes(n.type) && n.props?.eiid)
  const all: Choice[] = [...fields.map((item) => ({ item })), ...events.map((node) => ({ node }))]
  const forDid = (id: string) =>
    all.filter((x) => text('item' in x ? x.item.address.did : x.node.props?.did) === id)
  const ids = [
    ...new Set(
      [...fields.map((f) => text(f.address.did)), ...events.map((e) => text(e.props?.did))].filter(Boolean),
    ),
  ]
  const tiles = ids.map((id) => ({
    did: id,
    name: deviceName(id, c),
    roomName: text(snap.devices.get(id)?.roomName),
    model: text(snap.devices.get(id)?.model),
  }))
  const direct = g.nodes.filter((n) => ['deviceInput', 'onLoad', 'varChange', 'alarmClock'].includes(n.type))
  const controls: Field[] = !pick
    ? []
    : 'item' in pick
      ? [pick.item]
      : pick.direct
        ? []
        : rows(pick.node.props?.arguments).map((a) => ({
            kind: 'property',
            key: text(a.piid),
            dtype: text(a.dtype) || typeof targetValues(a)[0],
            read: true,
            preload: false,
            refs: [pick.node],
            values: targetValues(a),
            address: a,
            definition: argumentSpec(pick.node.props ?? {}, a, c),
          }))
  const chosen = pick ? eventOf(pick, at, values) : undefined
  const ready = chosen && s.events.length + (repeat ? 2 : 1) <= 4096 && (!repeat || at + gap <= 31 * 86400000)
  function add() {
    if (!chosen || !ready) return
    const events = [...s.events, chosen]
    if (repeat) events.push({ ...chosen, at: at + gap })
    change({
      ...s,
      untilMs: Math.max(s.untilMs, at + (repeat ? gap : 0)),
      events: events.sort((a, b) => a.at - b.at),
    })
    close()
  }
  function choose(choice: Choice) {
    const args = 'node' in choice && !choice.direct ? rows(choice.node.props?.arguments) : []
    set(Object.fromEntries(args.map((a) => [text(a.piid), fixedValue(a)])))
    select(choice)
  }
  function list(items: Choice[]) {
    return items.map((x, i) => (
      <button className="change-option" key={i} onClick={() => choose(x)}>
        {title(x, c)}
        <ChevronRight size={15} />
      </button>
    ))
  }
  return (
    <Sheet
      title={t('模拟一个变化', 'Simulate a change')}
      description={t('只改变这次预演，不会操作家里的设备。', 'This change only happens in the simulation.')}
      close={close}
      wide={!pick && !did && tiles.length > 3}
    >
      <div className="event-picker">
        {(did || pick) && (
          <button
            className="stage-link"
            onClick={() => {
              select(undefined)
              device('')
              set({})
            }}
          >
            <ArrowLeft size={14} />
            {t('重新选择', 'Choose again')}
          </button>
        )}
        {!pick && !did && (
          <>
            {!!tiles.length && (
              <DeviceGrid
                compact
                devices={tiles}
                t={t}
                choose={(d) => {
                  const choices = forDid(d.did)
                  if (choices.length === 1) choose(choices[0])
                  else device(d.did)
                }}
              />
            )}
            {!!forDid('').length && (
              <details>
                <summary>{t('改变规则变量', 'Change a variable')}</summary>
                {list(forDid(''))}
              </details>
            )}
            {!!direct.length && (
              <details>
                <summary>{t('直接触发指定步骤', 'Trigger a specific step')}</summary>
                <p className="subtle">
                  {t(
                    '跳过这一步的判断，设备状态保持原样。',
                    'Skip this step’s checks. Device values will not change.',
                  )}
                </p>
                {list(direct.map((node) => ({ node, direct: true })))}
              </details>
            )}
          </>
        )}
        {!pick && did && list(forDid(did))}
        {pick && (
          <>
            <h3>{title(pick, c)}</h3>
            {controls.map((i, k) => (
              <div className="event-value" key={i.key}>
                <span>
                  {'item' in pick
                    ? t('变为', 'Changes to')
                    : i.definition?.name === 'button-type'
                      ? t('选择按键', 'Button')
                      : t('选项 ', 'Value ') + (k + 1)}
                </span>
                <ValueControl
                  item={i}
                  label={'item' in pick ? title(pick, c) : title(pick, c) + ' ' + (k + 1)}
                  value={values[i.key]}
                  change={(v) => set({ ...values, [i.key]: v })}
                  c={c}
                />
              </div>
            ))}
            <div className="event-value">
              <span>{t('开始后', 'After start')}</span>
              <SpanInput ms={at} min={0} label={t('开始后', 'After start')} t={t} onChange={time} />
            </div>
            <label className="toggle">
              {t('再发生一次', 'Repeat once')}
              <Switch checked={repeat} onCheckedChange={again} />
            </label>
            {repeat && (
              <div className="event-value">
                <span>{t('间隔', 'Interval')}</span>
                <SpanInput ms={gap} label={t('间隔', 'Interval')} t={t} onChange={interval} />
              </div>
            )}
            {!('item' in pick) && pick.direct && (
              <p className="subtle">
                {t(
                  '只模拟触发信号，不会改变设备状态。',
                  'Only the signal is triggered. Device values stay unchanged.',
                )}
              </p>
            )}
            {at + (repeat ? gap : 0) > s.untilMs && (
              <p className="subtle">
                {t('预演将延长到这次变化。', 'The simulation will extend to include the change.')}
              </p>
            )}
            <div className="end">
              <Button variant="outline" onClick={close}>
                {t('取消', 'Cancel')}
              </Button>
              <Button disabled={!ready} onClick={add}>
                {t('添加到预演', 'Add to simulation')}
              </Button>
            </div>
          </>
        )}
      </div>
    </Sheet>
  )
}

export function RehearsalEvents(props: Props) {
  const { c, s, g, change } = props
  const { t } = c
  const [adding, open] = useState(false)
  const [take, more] = useState(8)
  const direct = s.events.some((e) => !!e.node)
  const available = g.nodes.some((n) =>
    ['deviceInput', 'deviceInputSetVar', 'varChange', 'alarmClock', 'onLoad', 'deviceGet', 'varGet'].includes(
      n.type,
    ),
  )
  if (!available && !s.events.length) return null
  return (
    <div className="event-rows">
      {s.events.slice(0, take).map((e, k) => (
        <div className="change-row" key={k}>
          <span title={clock(s, e.at)}>{e.at === 0 ? t('开始时', 'At start') : '+' + duration(e.at, t)}</span>
          <span>{eventName(e, g, c)}</span>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('移除变化 ', 'Remove change ') + (k + 1)}
            onClick={() => change({ ...s, events: s.events.filter((_, i) => i !== k) })}
          >
            <Trash2 />
          </Button>
        </div>
      ))}
      {s.events.length > take && (
        <button className="stage-link" onClick={() => more(take + 25)}>
          {t('更多变化', 'Show more')}
        </button>
      )}
      {direct && (
        <small>{t('指定步骤会直接触发，跳过该步骤的条件。', 'Direct triggers skip their own checks.')}</small>
      )}
      {available && (
        <button className="add-step" onClick={() => open(true)}>
          <Plus size={16} />
          {t('模拟一个变化', 'Simulate a change')}
        </button>
      )}
      {adding && <Compose {...props} close={() => open(false)} />}
    </div>
  )
}
