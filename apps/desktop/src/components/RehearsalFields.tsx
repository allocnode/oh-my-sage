import { useState, type ReactNode } from 'react'
import { RotateCcw, SlidersHorizontal, ToggleLeft } from 'lucide-react'
import { text } from '@/lib/home'
import { choices, fieldName, formatValue, deviceName, type Labels } from '@/lib/rehearsalText'
import { initialValues, kindOf, withInitial, type Input as Field, type Scalar } from '@/lib/rehearsal'
import { mins, type Scenario, type Text } from '@/lib/model'
import { PropertyChoices } from './PropertyChoices'
import { Choose } from './Fields'
import { DeviceArt } from './DeviceArt'
import { Button } from './ui/button'
import { Input } from './ui/input'

export function SpanInput({
  ms,
  min = 1,
  max = 31 * 86400000,
  t,
  label,
  onChange,
}: {
  ms: number
  min?: number
  max?: number
  t: Text
  label: string
  onChange: (next: number) => void
}) {
  const unit = ms > 0 && ms % (60 * mins) === 0 ? 60 * mins : ms > 0 && ms % mins === 0 ? mins : 1000
  const [scale, setScale] = useState(unit)
  return (
    <div className="span-control">
      <Input
        key={ms + '-' + scale}
        type="number"
        aria-label={label}
        min={min / scale}
        max={max / scale}
        step="any"
        defaultValue={Number((ms / scale).toFixed(8))}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault()
            e.currentTarget.blur()
          }
        }}
        onBlur={(e) => {
          const next = Math.round(e.currentTarget.valueAsNumber * scale)
          if (!Number.isSafeInteger(next) || next < min || next > max) {
            e.currentTarget.value = String(ms / scale)
            return
          }
          if (next !== ms) onChange(next)
        }}
      />
      <select
        aria-label={label + t('单位', ' unit')}
        value={scale}
        onChange={(e) => setScale(Number(e.target.value))}
      >
        <option value={1000}>{t('秒', 'sec')}</option>
        <option value={mins}>{t('分钟', 'min')}</option>
        <option value={60 * mins}>{t('小时', 'hr')}</option>
      </select>
    </div>
  )
}

export function FieldArt({ item, c, size = 40 }: { item: Field; c: Labels; size?: number }) {
  const did = text(item.address.did)
  if (did)
    return <DeviceArt name={deviceName(did, c)} model={text(c.snap.devices.get(did)?.model)} size={size} />
  const Icon = item.kind === 'register' ? ToggleLeft : SlidersHorizontal
  return (
    <i className="logic-glyph">
      <Icon size={16} />
    </i>
  )
}
export function ValueControl({
  item: i,
  value,
  change,
  c,
  label,
}: {
  item: Field
  value?: Scalar
  change: (v: Scalar | undefined) => void
  c: Labels
  label?: string
}) {
  const { t } = c
  const [typing, setTyping] = useState<string>()
  const name = label ?? fieldName(i, c)
  const meta = i.definition ?? c.snap.meta.get(i.key)
  const items = choices(i, meta)
  const selected = items.indexOf(value!)
  const fmt = (v: Scalar) => formatValue(i, v, c)
  if (items.length > 0 && items.length <= 5 && items.every((v) => fmt(v).length < 13)) {
    return (
      <PropertyChoices
        label={name}
        labels={items.map(fmt)}
        selected={selected}
        change={(idx) => change(items[idx])}
      />
    )
  }
  if (items.length > 0)
    return (
      <Choose
        label={name}
        value={selected < 0 ? '' : String(selected)}
        options={items.map((v, i) => [String(i), fmt(v)])}
        change={(v) => change(items[Number(v)])}
      />
    )
  const numeric = kindOf(i, meta) === 'number'
  const isStamp =
    i.kind === 'variable' && typeof value === 'number' && value > 946684800000 && value < 4102444800000
  if (isStamp)
    return (
      <Input
        type="datetime-local"
        step="0.001"
        aria-label={name}
        value={new Date(value + 8 * 60 * mins).toISOString().slice(0, -1)}
        onChange={(e) => {
          const n = e.target.valueAsNumber
          if (Number.isFinite(n)) change(n - 8 * 60 * mins)
        }}
      />
    )
  return (
    <Input
      key={i.key}
      type={numeric ? 'number' : 'text'}
      step={numeric ? 'any' : undefined}
      aria-label={name}
      placeholder={numeric ? t('填写数字', 'Number') : t('填写内容', 'Value')}
      value={typing ?? (value === undefined ? '' : value.toString())}
      onBlur={() => setTyping(undefined)}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          e.preventDefault()
          e.currentTarget.blur()
        }
      }}
      onChange={(e) => {
        const el = e.currentTarget
        setTyping(el.value)
        if (el.value === '' && numeric) {
          if (value !== undefined) change(undefined)
          return
        }
        const v = numeric ? el.valueAsNumber : el.value
        if (typeof v === 'number' && !Number.isFinite(v)) return
        if (value !== v) change(v)
      }}
    />
  )
}

export function StartingStates({
  c,
  scenario,
  change,
  required,
  loading,
}: {
  c: Labels
  scenario: Scenario
  change: (s: Scenario) => void
  required: Set<string>
  loading: boolean
}) {
  const { inputs, t, snap } = c
  const manual = initialValues(scenario)
  const all = [...inputs.values()].filter((i) => i.read)
  const visible = all.filter(
    (i) => i.kind === 'property' || i.preload || manual.has(i.key) || required.has(i.key),
  )
  const internal = all.filter((i) => !visible.includes(i))
  function row(i: Field) {
    const edited = manual.has(i.key)
    const current = snap.values.get(i.key)
    const value = edited ? manual.get(i.key) : current
    const missing = value === undefined && i.kind !== 'register'
    const name = fieldName(i, c)
    const hint = edited
      ? t('手动设定', 'Custom')
      : missing
        ? loading
          ? t('正在读取…', 'Reading…')
          : snap.devices.get(text(i.address.did))?.online === false
            ? t('设备离线，请选模拟状态', 'Offline · choose a test value')
            : t('没读到，请选模拟状态', 'Choose a test value')
        : i.kind === 'register'
          ? t('初始为关', 'Starts off')
          : t('中枢读取', 'From hub')
    return (
      <div
        key={i.key}
        className="starting-row"
        data-missing={missing && !loading}
        data-needed={required.has(i.key)}
      >
        <div className="state-identity">
          <FieldArt c={c} item={i} />
          <div>
            <b>{name}</b>
            <small>{hint}</small>
          </div>
        </div>
        <div className="state-choice">
          {edited && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('还原', 'Reset ') + name}
              title={
                current !== undefined
                  ? t('改回中枢读数', 'Use hub reading')
                  : t('清除手动设置', 'Clear custom value')
              }
              onClick={() => change(withInitial(scenario, i))}
            >
              <RotateCcw />
            </Button>
          )}
          <ValueControl
            item={i}
            c={c}
            value={value ?? (i.kind === 'register' ? false : undefined)}
            change={(v) => change(withInitial(scenario, i, v))}
          />
        </div>
      </div>
    )
  }
  return (
    <div className="starting-states">
      {visible.map(row)}
      {internal.length > 0 && (
        <details className="other-states">
          <summary>
            {t('规则内的其他状态', 'Other rule values')} <span>{internal.length}</span>
          </summary>
          {internal.map(row)}
        </details>
      )}
    </div>
  )
}

export function WindowFields({
  s,
  t,
  change,
  children,
}: {
  s: Scenario
  t: Text
  change: (next: Scenario) => void
  children?: ReactNode
}) {
  return (
    <div className="clock-setup">
      <label>
        <span>{t('预演日期', 'Date')}</span>
        <Input
          type="date"
          min="1971-01-01"
          max="2199-12-31"
          value={String(s.date ?? '')}
          onChange={(e) => {
            if (e.target.value) {
              const { weekday: _, ...next } = s
              change({ ...next, date: e.target.value })
            }
          }}
        />
      </label>
      <label>
        <span>{t('开始时间', 'Start time')}</span>
        <Input
          type="time"
          step="1"
          value={s.start || '00:00:00'}
          onChange={(e) => {
            if (e.target.value) change({ ...s, start: e.target.value })
          }}
        />
      </label>
      <div>
        <span>{t('预演时长', 'Duration')}</span>
        <SpanInput
          t={t}
          label={t('预演时长', 'Duration')}
          ms={s.untilMs}
          min={s.events.at(-1)?.at ?? 0}
          onChange={(untilMs) => change({ ...s, untilMs })}
        />
      </div>
      {children}
    </div>
  )
}
