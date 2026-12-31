import { useMemo, useState } from 'react'
import {
  ArrowRight,
  CalendarClock,
  ChevronDown,
  FileText,
  GitBranch,
  Pencil,
  RotateCcw,
  Zap,
} from 'lucide-react'
import { object, text } from '@/lib/home'
import type { Graph, Card, Draft } from '@/lib/model'
import { changeCard, fieldOf, scalar, timerField, type Scalar } from '@/lib/rehearsal'
import {
  cardName,
  eventLabel,
  deviceName,
  fieldName,
  duration,
  timerName,
  type Labels,
} from '@/lib/rehearsalText'
import { DeviceArt } from './DeviceArt'
import { AutomationStage } from './AutomationStage'
import { Sheet } from './Fields'
import { SpanInput, ValueControl } from './RehearsalFields'
import { Button } from './ui/button'

const triggers = new Set(['deviceInput', 'deviceInputSetVar', 'varChange', 'alarmClock', 'timeRange'])
function wiring(graph: Graph) {
  const nodes = new Map(graph.nodes.map((n) => [n.id, n]))
  const previous = new Map<string, Card[]>()
  const next = new Map<string, Card[]>()
  for (const n of graph.nodes) {
    for (const paths of Object.values(object(n.outputs))) {
      if (!Array.isArray(paths)) continue
      for (const p of paths) {
        if (typeof p !== 'string') continue
        const target = nodes.get(p.slice(0, p.lastIndexOf('.')))
        if (!target) continue
        if (!previous.has(target.id)) previous.set(target.id, [])
        if (!next.has(n.id)) next.set(n.id, [])
        previous.get(target.id)!.push(n)
        next.get(n.id)!.push(target)
      }
    }
  }
  return { previous, next }
}
type Wires = ReturnType<typeof wiring>
function detail(n: Card, c: Labels, links: Wires) {
  const { t } = c
  const parents = links.previous.get(n.id) ?? []
  const next = links.next.get(n.id) ?? []
  if (n.type === 'statusLast' && parents.length) {
    const parent = parents[0]
    const all = parent.type === 'logicAnd'
    if (all || parent.type === 'logicOr') {
      const parts = (links.previous.get(parent.id) ?? []).map((node) => cardName(node, c))
      if (parts.length) return parts.join(all ? t(' 且 ', ' and ') : t(' 或 ', ' or '))
    }
    return cardName(parent, c)
  }
  if (timerField(n)) return next.map((child) => cardName(child, c)).join(' · ')
  if (n.type === 'deviceOutput' && parents.length)
    return t('来自', 'From ') + parents.map((x) => cardName(x, c)).join(' / ')
  return ''
}
function Timing({
  n,
  d,
  c,
  links,
  patch,
}: {
  n: Card
  d: Draft
  c: Labels
  links: Wires
  patch: (n: Card, patch: Record<string, unknown>) => void
}) {
  const { t } = c
  const k = timerField(n)!
  const ms = Number(n.props?.[k] ?? 0)
  const initial = d.before.nodes.find((before) => before.id === n.id && before.type === n.type)?.props?.[k]
  const changed = typeof initial === 'number' && ms !== initial
  const desc = detail(n, c, links)
  return (
    <div className="step-card time-card">
      <div className="time-title">
        <b>{timerName(n, c)}</b>
        <div className="time-options">
          {changed && (
            <button
              className="restore-time"
              onClick={() => patch(n, { [k]: initial })}
              aria-label={t('恢复原时间 ', 'Restore ') + duration(initial, t)}
            >
              <RotateCcw size={12} />
              {duration(initial, t)}
            </button>
          )}
          <SpanInput
            ms={ms}
            min={n.type === 'delay' ? 0 : 1}
            label={timerName(n, c)}
            t={t}
            onChange={(v) => patch(n, { [k]: v })}
          />
        </div>
      </div>
      {desc && (
        <p>
          {n.type === 'delay' ? t('到时', 'Then ') : ''}
          {desc}
        </p>
      )}
    </div>
  )
}
function canEdit(n: Card) {
  const p = n.props
  if (n.type === 'deviceOutput') return scalar(p?.value)
  return (
    n.type === 'deviceInput' &&
    !!p?.piid &&
    ((scalar(p.v1) && p.operator !== 'between') ||
      (p.operator === 'include' && Array.isArray(p.v1) && p.v1.length === 1 && scalar(p.v1[0])))
  )
}
type Props = { d: Draft; c: Labels; change: (next: Draft) => void }
export function GeekFlow({ d, c, change }: Props) {
  const { t, inputs, snap } = c
  const g = d.after
  const links = useMemo(() => wiring(g), [g])
  const { note, bindings } = c
  const [editing, edit] = useState<{ node: Card; value: Scalar | undefined }>()
  const item = editing && inputs.get(fieldOf(editing.node))
  const when = g.nodes.filter((n) => triggers.has(n.type) || n.type === 'onLoad')
  const timers = g.nodes.filter((n) => timerField(n))
  const actions = g.nodes.filter((n) => n.type === 'deviceOutput')
  const others = g.nodes.filter(
    (n) => !triggers.has(n.type) && !['nop', 'onLoad', 'deviceOutput'].includes(n.type) && !timerField(n),
  )
  const patch = (n: Card, value: Record<string, unknown>) =>
    change({ ...d, after: changeCard(g, n.id, value) })
  function step(n: Card) {
    const p = n.props ?? {}
    const i = inputs.get(fieldOf(n))
    const did = text(p.did)
    const display = cardName(n, c)
    const title = did && i?.kind !== 'property' ? deviceName(did, c) : i ? fieldName(i, c) : display
    const state =
      display === title ? '' : display.startsWith(title + ' · ') ? display.slice(title.length + 3) : display
    const editable = i?.kind === 'property' && canEdit(n)
    const glyph = did ? (
      <DeviceArt name={title} model={text(snap.devices.get(did)?.model)} size={42} />
    ) : (
      <i className="logic-glyph">{n.type === 'onLoad' ? <Zap size={17} /> : <CalendarClock size={17} />}</i>
    )
    const body = (
      <>
        {glyph}
        <span className="step-caption">
          <b>{title}</b>
          {!!state && <small>{state}</small>}
        </span>
        {editable && <Pencil size={15} />}
      </>
    )
    return (
      <div className="step-card" key={n.id}>
        {editable ? (
          <button
            className="step-summary"
            onClick={() =>
              edit({
                node: n,
                value: (n.type === 'deviceOutput' ? p.value : Array.isArray(p.v1) ? p.v1[0] : p.v1) as Scalar,
              })
            }
          >
            {body}
          </button>
        ) : (
          <div className="step-detail">{body}</div>
        )}
      </div>
    )
  }
  return (
    <div className="geek-flow">
      {g.cfg?.enable === false && (
        <div className="disabled-draft">
          <span>{t('这条规则已停用', 'This rule is disabled')}</span>
          <Button
            size="sm"
            variant="outline"
            onClick={() => change({ ...d, after: { ...g, cfg: { ...g.cfg, enable: true } } })}
          >
            {t('仅在预演里启用', 'Enable in simulation')}
          </Button>
        </div>
      )}
      {bindings && (
        <AutomationStage title={t('按键功能', 'Button controls')} kind="triggers">
          <div className="key-guide">
            <div className="key-device">
              <DeviceArt
                name={deviceName(bindings[0].event.did!, c)}
                model={text(snap.devices.get(bindings[0].event.did!)?.model)}
                size={46}
              />
              <b>{deviceName(bindings[0].event.did!, c)}</b>
            </div>
            {bindings.map(({ event, target }) => {
              const field = inputs.get(fieldOf(target))!
              const name = fieldName(field, c)
              return (
                <div key={target.id} className="key-map">
                  <span>{eventLabel(event, c)}</span>
                  <ArrowRight aria-hidden size={16} />
                  <DeviceArt
                    name={name}
                    model={text(snap.devices.get(text(target.props?.did))?.model)}
                    size={37}
                  />
                  <b>{name}</b>
                </div>
              )
            })}
          </div>
          <p className="key-explain">
            {t(
              '按一下就切换一次。开着就关，关着就开。',
              'Each press turns that device on if it is off, or off if it is on.',
            )}
          </p>
        </AutomationStage>
      )}
      {!bindings && when.length > 0 && (
        <AutomationStage title={t('触发条件', 'When this happens')} kind="triggers">
          <div className="step-list">{when.map(step)}</div>
        </AutomationStage>
      )}
      {!!timers.length && (
        <AutomationStage title={t('等待时间', 'Timing')} kind="timing">
          <div className="step-list">
            {timers.map((n) => (
              <Timing key={n.id} n={n} d={d} c={c} links={links} patch={patch} />
            ))}
          </div>
        </AutomationStage>
      )}
      {bindings && (
        <details className="rule-fold">
          <summary>
            <Pencil size={15} />
            {t('编辑开关动作', 'Edit switch actions')}
            <ChevronDown size={15} />
          </summary>
          <div className="step-list">
            {bindings.map(({ target, event, whenOff, whenOn }) => {
              return (
                <div key={target.id} className="edit-pair">
                  <b>{eventLabel(event, c)}</b>
                  {[whenOff, whenOn].map((n, j) => (
                    <div key={n.id}>
                      <small>{j === 0 ? t('如果原本关着', 'When off') : t('如果原本开着', 'When on')}</small>
                      {step(n)}
                    </div>
                  ))}
                </div>
              )
            })}
          </div>
        </details>
      )}
      {!bindings && !!actions.length && (
        <AutomationStage title={t('可能执行的动作', 'Possible actions')} kind="actions">
          <div className="step-list">{actions.map(step)}</div>
        </AutomationStage>
      )}
      {note && (
        <details className="rule-fold">
          <summary>
            <FileText size={15} />
            {t('规则备注', 'Rule notes')}
            <ChevronDown size={15} />
          </summary>
          <p className="note-copy">{note}</p>
        </details>
      )}
      {!!others.length && (
        <details className="rule-fold">
          <summary>
            <GitBranch size={15} />
            {t('查看判断和分支', 'Conditions and branches')}
            <ChevronDown size={15} />
          </summary>
          <div className="branch-list">
            {g.nodes
              .filter((n) => n.type !== 'nop')
              .map((n) => {
                const wires = links.next.get(n.id) ?? []
                return (
                  <div key={n.id}>
                    <b>{cardName(n, c)}</b>
                    {wires.map((target, index) => {
                      const secondary = ['output2', 'unmet'].some(
                        (key) =>
                          Array.isArray(n.outputs?.[key]) &&
                          n.outputs[key].some(
                            (s) => typeof s === 'string' && s.slice(0, s.lastIndexOf('.')) === target.id,
                          ),
                      )
                      return (
                        <small key={index}>
                          {secondary ? t('否则 → ', 'Otherwise → ') : '→ '}
                          {cardName(target, c)}
                        </small>
                      )
                    })}
                  </div>
                )
              })}
          </div>
        </details>
      )}
      {editing && item && (
        <Sheet
          close={() => edit(undefined)}
          title={fieldName(item, c)}
          description={
            editing.node.type === 'deviceOutput'
              ? t('修改预演中的动作，实际设备不会执行。', 'Set the simulated action only.')
              : t('修改触发条件，当前规则保持原样。', 'Change this condition in your local copy.')
          }
        >
          <div className="geek-edit">
            <b>{editing.node.type === 'deviceOutput' ? t('执行动作', 'Action') : t('触发条件', 'Trigger')}</b>
            <ValueControl
              item={item}
              value={editing.value}
              change={(value) => edit({ ...editing, value })}
              c={c}
            />
          </div>
          <div className="end">
            <Button variant="outline" onClick={() => edit(undefined)}>
              {t('取消', 'Cancel')}
            </Button>
            <Button
              disabled={editing.value === undefined}
              onClick={() => {
                const { node, value } = editing
                patch(
                  node,
                  node.type === 'deviceOutput'
                    ? { value }
                    : { v1: Array.isArray(node.props?.v1) ? [value] : value },
                )
                edit(undefined)
              }}
            >
              {t('应用到草稿', 'Apply to draft')}
            </Button>
          </div>
        </Sheet>
      )}
    </div>
  )
}
