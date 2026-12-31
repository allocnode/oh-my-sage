import { useState } from 'react'
import { ArrowUpRight, ChevronDown, Clock3, FlaskConical, LoaderCircle, Play, RefreshCw } from 'lucide-react'
import { type Draft, type Scenario, type Comparison, clock, mins } from '@/lib/model'
import {
  fieldOf,
  quickEvents,
  fixedValue,
  initialValues,
  withInitial,
  scalar,
  type Input as Field,
  type Scalar,
} from '@/lib/rehearsal'
import {
  eventName,
  eventLabel,
  localTime,
  blankResult,
  condition,
  actionName,
  warningLines,
  fieldName,
  formatValue,
  duration,
  type Labels,
} from '@/lib/rehearsalText'
import { Button } from './ui/button'
import { Sheet } from './Fields'
import { Outcome } from './Timeline'
import { StartingStates, WindowFields } from './RehearsalFields'
import { RehearsalEvents } from './RehearsalEvents'
import { Switch } from './ui/switch'

import { object, text } from '@/lib/home'
import { PropertyChoices } from './PropertyChoices'
import { Input } from './ui/input'

type Props = {
  d: Draft
  view: Draft
  c: Labels
  loading: boolean
  read?: () => void
  run: () => void
  change: (s: Scenario) => void
  result?: Comparison
  error?: string
}

function Suggested({ view, c, d, change }: Props) {
  const { t } = c
  const values = initialValues(view.scenario)
  const selected = new Map<Field, Scalar>()
  const candidates = d.after.nodes.filter(
    (n) => (n.type === 'deviceInput' || n.type === 'varChange') && n.props?.preload === true,
  )
  for (const n of candidates) {
    const field = c.inputs.get(fieldOf(n))
    const p = n.props ?? {}
    const v = fixedValue(p)
    if (!field || !scalar(v) || selected.has(field)) return null
    selected.set(field, v)
  }
  if (!selected.size || selected.size > 3 || [...selected].every(([i, v]) => values.get(i.key) === v))
    return null
  const summary = [...selected]
    .map(([i, v]) => fieldName(i, c) + ' ' + formatValue(i, v, c))
    .join(t('，', ', '))
  return (
    <button
      className="try-states"
      onClick={() => {
        let s = d.scenario
        for (const [i, v] of selected) s = withInitial(s, i, v)
        change(s)
      }}
    >
      <FlaskConical size={15} />
      <span>{t('试试「' + summary + '」', 'Try ' + summary)}</span>
    </button>
  )
}

function Verdict({
  view,
  c,
  result: r,
  error,
  loading,
  run,
  change,
  d,
  missing,
}: Props & { missing: number }) {
  const [open, show] = useState(false)
  const { t } = c
  const single = JSON.stringify(view.before) === JSON.stringify(view.after)
  const first = r?.after.actions[0]
  const failed =
    !first &&
    r?.after.complete &&
    r.after.timeline.find(
      (entry) =>
        entry.event === 'state' &&
        entry.detail === false &&
        entry.type === 'deviceInput' &&
        entry.at === 0 &&
        view.after.nodes.some((n) => n.id === entry.node && n.props?.preload === true),
    )
  const unmet = failed && view.after.nodes.find((n) => n.id === failed.node)
  const input = unmet && c.inputs.get(fieldOf(unmet))
  const state = input && initialValues(view.scenario).get(input.key)
  const issues = r ? warningLines(r, view.before, view.after, c) : []
  const title = error
    ? t('没能完成这次预演', 'Could not finish this run')
    : loading
      ? t('正在读取开始状态…', 'Reading starting values…')
      : !r
        ? t('正在预演…', 'Simulating…')
        : issues.length
          ? t('请先补充预演条件', 'Check the starting conditions')
          : blankResult(r, t)
  const scheduled = view.after.nodes.some((n) => n.type === 'alarmClock' || n.type === 'timeRange')
  const when = (a: NonNullable<typeof first>) =>
    scheduled || a.at >= 60 * mins
      ? localTime(a.time, t).replace(/(\d{2}:\d{2}):00$/, '$1')
      : a.at === 0
        ? t('立即', 'Now')
        : duration(a.at, t) + t('后', ' later')
  const extend = r && (!r.before.windowSufficient || !r.after.windowSufficient)
  const canExtend = d.scenario.untilMs < 31 * 1440 * mins
  const action = (a: typeof first) =>
    a ? when(a) + ' · ' + actionName(a, c) : t('无设备动作', 'No device action')
  const rows = r?.after.actions ?? []
  return (
    <div className="forecast" data-attention={!!error || !!issues.length} data-od-id="rehearsal-result">
      <div className="forecast-bar">
        <span>
          {!error && !r ? (
            <LoaderCircle size={15} className="animate-spin" />
          ) : (
            <Play size={13} fill="currentColor" />
          )}
          {c.bindings && d.scenario.events[0]?.eiid && d.scenario.events.length === 1
            ? t(eventLabel(d.scenario.events[0], c) + '后', 'After · ' + eventLabel(d.scenario.events[0], c))
            : t('预演结果', 'Prediction')}
        </span>
        {r && (
          <button onClick={() => show(true)}>
            {t('查看执行过程', 'View trace')} <ArrowUpRight size={15} />
          </button>
        )}
      </div>
      <div className="forecast-body" aria-live="polite">
        {error ? (
          <>
            <b>{title}</b>
            <p>{error}</p>
            <Button variant="outline" size="sm" onClick={run}>
              {t('重试', 'Retry')}
            </Button>
          </>
        ) : issues.length ? (
          <>
            <b>{title}</b>
            {missing > 0 ? (
              <p>
                {t(
                  '下面有 ' + missing + ' 项状态没读到，选好后会自动预演。',
                  'Choose the ' + missing + ' missing starting values below to run the simulation.',
                )}
              </p>
            ) : (
              issues.slice(0, 3).map((i) => <p key={i}>{i}</p>)
            )}
          </>
        ) : !r ? (
          <b>{title}</b>
        ) : single ? (
          <>
            {!first ? (
              <>
                <b>{title}</b>
                {input && unmet && state !== undefined && !view.scenario.events.length && (
                  <p>
                    {t('开始时', 'At the start, ') +
                      fieldName(input, c) +
                      t('为「', ' is “') +
                      formatValue(input, state, c) +
                      t('」，未满足「', '”. The rule checks for “') +
                      condition(input, unmet, c) +
                      t('」。', '”.')}
                  </p>
                )}
              </>
            ) : (
              rows.slice(0, 3).map((a, i) => (
                <div key={i} className="prediction-row">
                  {!(c.bindings && a.at === 0) && <span>{when(a)}</span>}
                  <b>{actionName(a, c)}</b>
                </div>
              ))
            )}
            {rows.length > 3 && (
              <small>{t('共 ', 'Total ') + rows.length + t(' 个设备动作', ' actions')}</small>
            )}
          </>
        ) : (
          <>
            <div className="prediction-row">
              <span>{t('原规则', 'Original')}</span>
              <b>{action(r.before.actions[0])}</b>
            </div>
            <div className="prediction-row">
              <span>{t('修改后', 'Edited')}</span>
              <b>{action(first)}</b>
            </div>
            {r.complete && (
              <p>
                {r.changed
                  ? t('两版结果有变化，可查看完整过程。', 'The two runs differ. See the full trace.')
                  : t('在这个场景下没有差异。', 'No difference in this scenario.')}
              </p>
            )}
          </>
        )}
        {extend && (
          <p>
            {t('预演结束时还有计时器在运行。', 'A timer is still running. ')}
            {canExtend && (
              <button
                className="text-link"
                onClick={() =>
                  change({
                    ...d.scenario,
                    untilMs: Math.min(31 * 1440 * mins, Math.max(2 * d.scenario.untilMs, 10 * mins)),
                  })
                }
              >
                {t('延长预演', 'Extend run')}
              </button>
            )}
          </p>
        )}
      </div>
      {open && r && (
        <Sheet
          wide
          title={t('执行过程', 'Execution trace')}
          description={view.title}
          close={() => show(false)}
        >
          <div className="simulator report-detail">
            <Outcome draft={view} report={r} t={t} labels={c} />
          </div>
        </Sheet>
      )}
    </div>
  )
}

export function RehearsalPanel(props: Props) {
  const { c, d, loading, read, change, result, run } = props
  const { snap, t } = c
  const s = d.scenario
  const shortcuts =
    d.after.cfg?.enable === false ? [] : (c.bindings?.map((b) => b.event) ?? quickEvents(d.after))
  const sameDevice = new Set(shortcuts.map((e) => e.did)).size === 1
  const chosen = shortcuts.findIndex((e) => JSON.stringify(e) === JSON.stringify(s.events[0]))
  const isToggle = !!c.bindings && d.after.cfg?.enable !== false
  const showPad = shortcuts.length > 0 && shortcuts.length <= 8
  const customEvents = <RehearsalEvents c={c} g={d.after} s={s} change={change} />
  const required = new Set<string>()
  const starting = initialValues(props.view.scenario)
  for (const k of ['before', 'after'] as const) {
    for (const w of result?.[k].warnings ?? []) {
      const n = d[k].nodes.find((n) => n.id === w.node)
      if (n && ['missing_preload', 'missing_or_invalid_sample', 'unknown_variable'].includes(w.code)) {
        const field = c.inputs.get(fieldOf(n))
        if (field && field.read && !starting.has(field.key)) required.add(field.key)
      }
    }
  }
  const hasInputs = [...c.inputs.values()].some((i) => i.read)
  const canRead = [...c.inputs.values()].some((i) => i.read && i.kind !== 'register')
  const timed = d.after.nodes.some((n) => ['timeRange', 'alarmClock'].includes(n.type))
  const calendarIssue = result?.after.warnings.some((w) =>
    ['unknown_time_filter', 'unknown_alarm_or_calendar'].includes(w.code),
  )
  return (
    <section className="rehearsal-panel" data-od-id="starting-state">
      <div className="simulation-header">
        <h2>
          <FlaskConical size={18} />
          {isToggle ? t('试按开关', 'Try the switch') : t('模拟场景', 'Simulation')}
        </h2>
        {!isToggle && (
          <Button size="sm" onClick={run} disabled={loading}>
            <Play />
            {t('预演', 'Run')}
          </Button>
        )}
      </div>
      <p className="subtle">
        {isToggle
          ? t('点一下看结果，不会真的开关设备。', 'Test one press without controlling any devices.')
          : t(
              '更改后自动预演，不会操作真实设备。',
              'Runs automatically. Your actual devices stay unchanged.',
            )}
      </p>
      {showPad && (
        <div className="test-pad" role="group" aria-label={t('选择要模拟的操作', 'Choose a test action')}>
          {shortcuts.map((event, i) => (
            <button
              key={i}
              type="button"
              aria-pressed={chosen === i}
              disabled={chosen < 0 && s.events.length >= 4096}
              onClick={() => {
                const rest = chosen >= 0 ? s.events.slice(1) : s.events
                change({ ...s, events: chosen === i ? rest : [event, ...rest] })
              }}
            >
              {sameDevice ? eventLabel(event, c) : eventName(event, d.after, c)}
            </button>
          ))}
        </div>
      )}
      {!(isToggle && showPad && !s.events.length && !props.error) && (
        <Verdict {...props} missing={required.size} />
      )}
      {hasInputs && (
        <div className="scenario-part">
          <div className="part-title">
            <h3>{isToggle ? t('按下前的状态', 'Before the press') : t('开始时', 'Starting values')}</h3>
            {read && canRead && (
              <button className="refresh-values" onClick={read} disabled={loading}>
                <RefreshCw className={loading ? 'animate-spin' : ''} size={14} />
                {loading
                  ? t('读取中', 'Reading')
                  : snap.at
                    ? t('刷新状态', 'Refresh')
                    : t('读取当前状态', 'Use current values')}
              </button>
            )}
          </div>
          <StartingStates c={c} change={change} scenario={s} required={required} loading={loading} />
          {!loading && <Suggested {...props} />}
        </div>
      )}
      {isToggle ? (
        <details className="rule-fold">
          <summary>
            {t('模拟连续操作', 'Test a sequence')}
            {s.events.length > 1 && ' · ' + s.events.length}
            <ChevronDown size={15} />
          </summary>
          {customEvents}
        </details>
      ) : (
        customEvents
      )}
      <details className="rule-fold simulation-clock" open={timed || calendarIssue || undefined}>
        <summary>
          <Clock3 size={15} />
          {t('起始时间与时长', 'Time window')}{' '}
          <span>
            {clock(s, 0)} · {duration(s.untilMs, t)}
          </span>
          <ChevronDown size={15} />
        </summary>
        <WindowFields s={s} t={t} change={change}>
          {timed && <CalendarValues c={c} d={d} change={change} />}
        </WindowFields>
        {d.after.nodes.some((n) => n.type === 'onLoad' || n.props?.preload === true) && (
          <label className="toggle">
            {t('模拟规则刚启用', 'Simulate rule startup')}
            <Switch checked={s.onLoad !== false} onCheckedChange={(onLoad) => change({ ...s, onLoad })} />
          </label>
        )}
      </details>
    </section>
  )
}

function CalendarValues({ d, c, change }: Pick<Props, 'd' | 'c' | 'change'>) {
  const s = d.scenario
  const { t } = c
  const calendar = object(s.calendar)
  const keys = new Set<string>()
  const offset = [0]
  for (const n of [...d.before.nodes, ...d.after.nodes]) {
    if (!['alarmClock', 'timeRange'].includes(n.type)) continue
    const p = n.props ?? {}
    if (typeof object(p.filter).inHoliday === 'boolean') {
      keys.add('holiday')
      if (n.type === 'timeRange' && Number(object(p.start).hour) > Number(object(p.end).hour))
        offset.push(1440)
    }
    if (p.type === 'sunrise' || p.type === 'sunset') {
      keys.add(p.type === 'sunrise' || p.isSunset === false ? 'sunrise' : 'sunset')
      if (Number.isFinite(Number(p.offset))) offset.push(Number(p.offset))
    }
  }
  if (!keys.size) return null
  const [hh, mm, ss = 0] = (s.start || '00:00').split(':').map(Number)
  const day = 86400000
  const start = (hh * 3600 + mm * 60 + ss) * 1000
  const first = Math.max(-1, Math.floor((start - Math.max(...offset) * mins) / day))
  const end = Math.min(32, Math.floor((start + s.untilMs - Math.min(...offset) * mins) / day))
  const base = Date.parse(text(s.date) || '2024-01-01')
  if (!Number.isFinite(base)) return null
  return (
    <div className="calendar-values">
      {Array.from({ length: end - first + 1 }, (_, index) => {
        const date = new Date(base + (index + first) * day).toISOString().slice(0, 10)
        const values = object(calendar[date])
        const set = (key: string, value: Scalar) =>
          change({ ...s, calendar: { ...calendar, [date]: { ...values, [key]: value } } })
        return (
          <div key={date}>
            <small>{date}</small>
            {keys.has('holiday') && (
              <PropertyChoices
                label={date + t('日期类型', ' day type')}
                labels={[t('工作日', 'Workday'), t('节假日', 'Holiday')]}
                selected={values.holiday === true ? 1 : values.holiday === false ? 0 : -1}
                change={(i) => set('holiday', !!i)}
              />
            )}
            {['sunrise', 'sunset']
              .filter((k) => keys.has(k))
              .map((k) => (
                <label key={k}>
                  {k === 'sunrise' ? t('日出', 'Sunrise') : t('日落', 'Sunset')}
                  <Input type="time" value={text(values[k])} onChange={(e) => set(k, e.target.value)} />
                </label>
              ))}
          </div>
        )
      })}
    </div>
  )
}
