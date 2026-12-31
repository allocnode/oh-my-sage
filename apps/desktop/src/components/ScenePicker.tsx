import { useLayoutEffect, useRef, useState } from 'react'
import {
  Power,
  SlidersHorizontal,
  Wind,
  ArrowLeft,
  Check,
  ChevronRight,
  CirclePlay,
  LoaderCircle,
  Minus,
  Plus,
  RefreshCw,
  Waypoints,
} from 'lucide-react'
import type { Text } from '@/lib/model'
import { isCamera3Pro } from '@/lib/home'
import type { Catalog, DeviceCard, MobileScene } from '@/lib/mobileScenes'
import {
  cardTitle,
  matchCard,
  rowFor,
  unitLabel,
  type CardOption,
  type SceneIndex,
  type SceneItem,
  type StepRow,
} from '@/lib/sceneCards'
import { PropertyChoices } from './PropertyChoices'
import { DeviceArt } from './DeviceArt'
import { DeviceGrid, Finder } from './DeviceGrid'
import { Button } from './ui/button'

export type Pick = {
  kind: 'actions' | 'triggers' | 'scene' | 'reuse'
  did?: string
  edit?: StepRow
  batch?: StepRow[]
}
type Props = {
  t: Text
  items: SceneIndex
  catalog?: Catalog
  reload?: () => void
  pick: Pick
  goto: (next?: Pick) => void
  scenes: MobileScene[]
  apply: (rows: Omit<StepRow, 'key'>[]) => void
  borrow: (scene: MobileScene) => void
}

export function ScenePicker({ t, items, catalog, reload, pick, goto, scenes, apply, borrow }: Props) {
  const [query, search] = useState('')
  const trigger = pick.kind === 'triggers'
  const scene = pick.kind === 'scene'
  const isList = scene || pick.kind === 'reuse'
  const device = pick.did ? items.get(pick.did) : undefined
  const kind = trigger ? 'triggers' : 'actions'
  const devices = [...items.values()].filter((d) => d[kind].length)
  const title = scene
    ? t('运行手动场景', 'Run a scene')
    : isList
      ? t('沿用触发条件', 'Reuse triggers')
      : trigger
        ? t('选择触发设备', 'Choose a sensor or device')
        : t('选择要控制的设备', 'Choose a device')
  const back = () => goto(device && !pick.edit && !pick.batch ? { kind } : undefined)
  const matches = scenes.filter((s) => s.name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()))
  return (
    <section data-od-id="device-picker" className="scene-picker">
      <div className="picker-heading">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('返回', 'Back')}
          className={isList || device || trigger ? '' : 'narrow-only'}
          onClick={back}
        >
          <ArrowLeft />
        </Button>
        {device && <DeviceArt name={device.name} model={device.model} size={50} />}
        <div>
          <h2>{device?.name ?? title}</h2>
          {device && (
            <small>
              {[device.room, trigger ? t('触发条件', 'Trigger') : t('执行动作', 'Action')]
                .filter(Boolean)
                .join(' · ')}
            </small>
          )}
        </div>
        {!isList && !device && <span className="meta">{devices.length || ''}</span>}
      </div>
      {isList ? (
        <div className="picker-library">
          <Finder
            t={t}
            hint={scene ? t('搜索手动场景', 'Find a scene') : t('搜索自动化', 'Find an automation')}
            query={query}
            change={search}
          />
          {matches.map((s) => (
            <button
              type="button"
              key={s.id}
              onClick={() => (scene ? apply([{ step: { label: s.name, target: s.id } }]) : borrow(s))}
            >
              {scene ? <CirclePlay size={18} /> : <Waypoints size={18} />}
              <span>{s.name}</span>
              <ChevronRight size={16} />
            </button>
          ))}
          {!matches.length && <p className="empty">{t('没有找到匹配项', 'No matches')}</p>}
        </div>
      ) : (
        <>
          <div className="picker-directory" hidden={!!device}>
            {!catalog && reload && (
              <div role="status" className="picker-message">
                <LoaderCircle className="animate-spin" size={16} />
                {t('正在读取设备和可用选项…', 'Loading device options…')}
              </div>
            )}
            {catalog?.partial && (
              <div className="picker-message">
                {catalog.status === 'ok'
                  ? t('部分设备的选项还没加载。', 'Some device options are unavailable.')
                  : t(
                      '未能加载设备，可沿用已有动作。',
                      'Could not load devices. Saved actions are still available.',
                    )}
                <Button size="sm" variant="ghost" onClick={reload}>
                  <RefreshCw />
                  {t('重试', 'Retry')}
                </Button>
              </div>
            )}
            {(!!catalog || !reload) && (
              <DeviceGrid
                t={t}
                compact
                devices={devices}
                empty={
                  trigger
                    ? t('这个家庭暂无可用的设备触发条件。', 'No device triggers found in this home.')
                    : t('暂无可用的设备动作。', 'No device actions found.')
                }
                choose={(d) => goto({ kind, did: d.did, edit: pick.edit })}
              />
            )}
          </div>
          {device && (
            <Options
              key={device.did + kind + (pick.edit?.key ?? '')}
              t={t}
              device={device}
              trigger={trigger}
              edit={pick.edit}
              batch={pick.batch}
              apply={apply}
            />
          )}
        </>
      )}
    </section>
  )
}

function startValue(card: DeviceCard, value?: number | boolean | null) {
  const r = card.range
  if (!r) return undefined
  const raw =
    typeof value === 'number' ? value : typeof card.setting === 'number' ? card.setting : (r.min + r.max) / 2
  return snap(card, raw)
}
function snap(card: DeviceCard, v: number) {
  const { min, max, step } = card.range!
  const increments = Math.min(
    Math.floor((max - min) / step + 1e-8),
    Math.max(0, Math.round((v - min) / step)),
  )
  return Number((min + step * increments).toFixed(8))
}
type Selected = { card: CardOption; value?: number }

function Options({
  t,
  device,
  trigger,
  edit,
  batch,
  apply,
}: {
  t: Text
  device: SceneItem
  trigger: boolean
  edit?: StepRow
  batch?: StepRow[]
  apply: Props['apply']
}) {
  const cards: CardOption[] = device[trigger ? 'triggers' : 'actions']
  const single = !!edit || trigger
  const [selected, choose] = useState<Selected[]>(() => {
    return (batch ?? (edit ? [edit] : [])).flatMap((row) => {
      const card = row.choice
        ? cards.find((c) => c.id === row.choice?.card)
        : matchCard(
            row.step,
            cards.filter((c) => !c.reuse),
          )
      return card ? [{ card, value: startValue(card, row.step.setting) }] : []
    })
  })
  const groups = new Map<string, CardOption[]>()
  for (const card of cards) {
    const key = !trigger && !card.range && !card.reuse && card.field?.startsWith('p.') ? card.field : card.id
    groups.set(key, [...(groups.get(key) ?? []), card])
  }
  const visibleGroups = [...groups.entries()]
  if (edit?.step.field) {
    const index = visibleGroups.findIndex(([, options]) => options.some((c) => c.field === edit.step.field))
    if (index > 0) visibleGroups.unshift(...visibleGroups.splice(index, 1))
  }
  function toggle(card: CardOption) {
    if (selected.some((s) => s.card.id === card.id)) {
      choose(selected.filter((s) => s.card.id !== card.id))
      return
    }
    const candidate = { card, value: startValue(card) }
    const i = selected.findIndex((s) => card.field?.startsWith('p.') && card.field === s.card.field)
    if (single) choose([candidate])
    else if (i < 0) choose([...selected, candidate])
    else choose(selected.map((s, j) => (i === j ? candidate : s)))
  }
  return (
    <>
      <div className="picker-options">
        <p className="subtle">
          {trigger
            ? t('当以下情况发生', 'When this happens')
            : single
              ? t('选择新的动作', 'Choose a replacement')
              : t('可同时选择多项', 'Select one or more actions')}
        </p>
        {!trigger &&
          isCamera3Pro(device.model) &&
          !cards.some((card) => /校准|calibrat/i.test(card.name)) && (
            <p className="subtle">
              {t(
                '要校准云台，请在「设备」中打开这台摄像机，选择「云台与校准」。',
                'To calibrate, open this camera under Devices and select Camera.',
              )}
            </p>
          )}
        {visibleGroups.map(([key, group]) => {
          const card = group[0]
          if (group.length > 1) {
            const power = group.every((c) => typeof c.setting === 'boolean')
            const wind = group.every((c) => /低风|中风|高风|风速/.test(c.name))
            const mode = group.every((c) => /模式|制冷|制热|送风|除湿/.test(c.name))
            const groupName = power
              ? t('开关', 'Power')
              : wind
                ? t('风速', 'Fan speed')
                : mode
                  ? t('模式', 'Mode')
                  : t('选择一项', 'Choose one')
            const Icon = power ? Power : wind ? Wind : SlidersHorizontal
            return (
              <div className="property-set" key={key}>
                <div>
                  <Icon size={15} />
                  {groupName}
                </div>
                <PropertyChoices
                  labels={group.map((c) => cardTitle(c, t))}
                  label={groupName}
                  selected={group.findIndex((c) => selected.some((s) => s.card.id === c.id))}
                  change={(i) => toggle(group[i])}
                />
              </div>
            )
          }
          const current = selected.find((s) => s.card.id === card.id)
          const name = cardTitle(card, t)
          return (
            <div key={card.id} className="device-option" data-checked={!!current}>
              <button type="button" aria-pressed={!!current} onClick={() => toggle(card)}>
                <span>
                  {name}
                  {card.reuse && card.reuse.step.delay
                    ? ' · ' + t('延时 ', 'Delay ') + card.reuse.step.delay + 's'
                    : ''}
                </span>
                {card.reuse && <small>{t('已有动作', 'Saved')}</small>}
                <i aria-hidden>{current && <Check size={13} strokeWidth={2.5} />}</i>
              </button>
              {card.range && current?.value != null && (
                <ValueSlider
                  t={t}
                  card={card}
                  value={current.value}
                  change={(value) => {
                    choose(selected.map((s) => (s.card === card ? { ...s, value } : s)))
                  }}
                />
              )}
            </div>
          )
        })}
      </div>
      <div className="picker-apply">
        <Button
          disabled={!selected.length}
          onClick={() => apply(selected.map(({ card, value }) => rowFor(device, card, value)))}
        >
          {edit || batch ? <Check /> : <Plus />}
          {edit || batch
            ? t('完成修改', 'Apply changes')
            : trigger
              ? t('添加触发条件', 'Use trigger')
              : t('添加到自动化', 'Add to automation')}
          {!single && !batch && selected.length > 0 && ' (' + selected.length + ')'}
        </Button>
      </div>
    </>
  )
}

function ValueSlider({
  t,
  card,
  value,
  change,
}: {
  t: Text
  card: DeviceCard
  value: number
  change: (n: number) => void
}) {
  const slider = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    slider.current?.scrollIntoView?.({ block: 'nearest' })
  }, [])
  const { min, max, step, unit } = card.range!
  const label = cardTitle(card, t)
  const symbol = unitLabel(unit)
  const [draft, setDraft] = useState<string>()
  const bump = (v: number) => {
    setDraft(undefined)
    change(snap(card, v))
  }
  return (
    <div ref={slider} className="value-slider">
      <div>
        <Button
          variant="outline"
          size="icon-sm"
          disabled={value <= min}
          aria-label={t('调低', 'Decrease ') + label}
          onClick={() => bump(value - step)}
        >
          <Minus />
        </Button>
        <label>
          <input
            type="number"
            aria-label={label + t('数值', ' value')}
            min={min}
            max={max}
            step={step}
            value={draft ?? value}
            onChange={(e) => {
              setDraft(e.target.value)
              if (Number.isFinite(e.target.valueAsNumber)) change(snap(card, e.target.valueAsNumber))
            }}
            onBlur={() => setDraft(undefined)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') e.currentTarget.blur()
            }}
          />
          {symbol}
        </label>
        <Button
          variant="outline"
          size="icon-sm"
          disabled={value + step > max + 1e-8}
          aria-label={t('调高', 'Increase ') + label}
          onClick={() => bump(value + step)}
        >
          <Plus />
        </Button>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        aria-label={label}
        value={value}
        aria-valuetext={String(value) + symbol}
        onChange={(e) => bump(Number(e.target.value))}
      />
      <div>
        <small>
          {min}
          {symbol}
        </small>
        <small>
          {max}
          {symbol}
        </small>
      </div>
    </div>
  )
}
