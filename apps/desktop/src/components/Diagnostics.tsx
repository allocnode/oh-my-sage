import { useState, useEffect } from 'react'
import { native } from '@/lib/native'
import { errorLabel, type Text, type Rule } from '@/lib/model'
import { object, property, reading, route, rows, text, timestamp, type Data } from '@/lib/home'
import { diagnostics, issueName, type TraceSource } from '@/lib/diagnosis'
import { nameFor } from '@/lib/rehearsalText'
import { Choose, Table } from './Fields'
import { Button } from './ui/button'

type Props = { t: Text }
export function Period({ t, minutes, change }: { t: Text; minutes: number; change: (v: number) => void }) {
  return (
    <div className="home-tabs">
      {(
        [
          [15, t('15 分钟', '15 min')],
          [60, t('1 小时', 'Hour')],
          [1440, t('24 小时', 'Day')],
          [10080, t('7 天', 'Week')],
        ] as const
      ).map(([value, label]) => (
        <button key={value} aria-pressed={minutes === value} onClick={() => change(value)}>
          {label}
        </button>
      ))}
    </div>
  )
}
function propName(p: Data, t: Text) {
  return [nameFor(p, t), property(p)].filter(Boolean).join(' · ')
}
export function HistoryReport({ data, t }: { data: Data; t: Text }) {
  const [filter, setFilter] = useState('*')
  const [changes, onlyChanges] = useState(false)
  const points = rows(data.readings)
  const props = rows(data.properties)
  const labels = new Map([...points, ...props].map((p) => [property(p), propName(p, t)]))
  const selected = labels.has(filter) ? filter : '*'
  const stats = props.filter((p) => selected === '*' || property(p) === selected)
  const last = new Map<string, unknown>()
  const shown = points
    .filter((p) => {
      const id = property(p)
      if (selected !== '*' && id !== selected) return false
      if (p.error || p.stale) {
        last.delete(id)
        return true
      }
      const same = last.has(id) && last.get(id) === p.value
      last.set(id, p.value)
      return !changes || !same
    })
    .reverse()
  return (
    <>
      <p>
        {t('实际采样', 'Observed')} · {timestamp(data.sampledFrom, t)} – {timestamp(data.sampledTo, t)}
      </p>
      <p className="subtle">
        {t(
          '仅统计已采集的数据。没有记录的时段不能判断设备是否关机。',
          'Only recorded samples are counted. Gaps do not imply the device was off.',
        )}
      </p>
      {data.eventGapAt != null && (
        <p className="warning">
          {t('事件上报曾中断', 'Event delivery gap')} · {timestamp(data.eventGapAt, t)}
        </p>
      )}
      {data.retentionLimited === true && (
        <p className="warning">
          {t('部分较早的数据已超出保留范围。', 'Some older records are outside the retention window.')}
        </p>
      )}
      {data.truncated === true && (
        <p className="warning">
          {t('下表仅列最近的记录', 'Showing latest samples')} · {points.length} / {text(data.total)}
        </p>
      )}
      {!!labels.size && (
        <div className="home-row">
          <Choose
            label={t('筛选属性', 'Filter property')}
            options={[['*', t('全部属性', 'All properties')], ...labels]}
            value={selected}
            change={setFilter}
          />
          <Button
            size="sm"
            variant={changes ? 'secondary' : 'outline'}
            aria-pressed={changes}
            onClick={() => onlyChanges((v) => !v)}
          >
            {t('隐藏重复读数', 'Hide repeated values')}
          </Button>
        </div>
      )}
      {stats.length > 0 && (
        <Table
          t={t}
          headers={[
            t('属性', 'Property'),
            t('变化次数', 'Changes'),
            t('最小至最大', 'Min to max'),
            t('读取失败', 'Failed reads'),
          ]}
          items={stats.map((p) => [
            propName(p, t),
            text(p.changes),
            typeof p.min === 'number' && typeof p.max === 'number'
              ? p.min + ' – ' + p.max + ' ' + text(p.unit)
              : '—',
            text(p.errors),
          ])}
        />
      )}
      <Table
        t={t}
        empty={t('这个时段没有采集到该属性的读数。', 'No samples for this selection.')}
        headers={[t('属性', 'Property'), t('读数', 'Value'), t('来源', 'Source'), t('时间', 'Time')]}
        items={shown.map((p) => [
          propName(p, t),
          p.error ? issueName(p.error, t) : reading(p, t),
          route(p.source, t),
          timestamp(p.observedAt ?? p.readAt, t),
        ])}
      />
    </>
  )
}

async function readTrace(
  rule: Rule,
  minutes: number,
  devices: TraceSource['devices'],
  refresh: boolean,
): Promise<TraceSource> {
  const [data, page] = await Promise.all([
    native.read('trace', {
      id: rule.id,
      minutes,
      limit: 500,
      allowHa: false,
      ...(refresh ? { maxAgeSeconds: 0 } : {}),
    }),
    native.graph(rule.id).catch(() => undefined),
  ])
  const graph =
    page?.graph?.id === rule.id && typeof data.hash === 'string' && data.hash === object(page).hash
      ? page.graph
      : undefined
  if (data.id != null && data.id !== rule.id) throw Error('invalid_response')
  return { rule, data, graph, devices }
}
export function Trace({ rule, t }: Props & { rule: Rule }) {
  const [minutes, period] = useState(60)
  const [choices, setChoices] = useState<Rule[]>([])
  const [second, select] = useState<Rule>()
  const [sources, set] = useState<TraceSource[]>([])
  const [error, fail] = useState('')
  const [version, refresh] = useState(0)
  const [loading, busy] = useState(true)
  useEffect(() => {
    let live = true
    if (!document.hidden)
      native
        .rules()
        .then(({ graphs }) => {
          if (live) setChoices(graphs.filter((r) => r.id !== rule.id))
        })
        .catch(() => {})
    return () => {
      live = false
    }
  }, [rule.id, version])
  useEffect(() => {
    let live = true
    busy(true)
    set([])
    fail('')
    async function load() {
      if (!live) return
      if (document.hidden) throw Error('unavailable')
      const devices = await native
        .devices()
        .then((x) => x.devices)
        .catch(() => [])
      if (!live) return
      const result = await Promise.allSettled(
        (second ? [rule, second] : [rule]).map((r) => readTrace(r, minutes, devices, version > 0)),
      )
      if (!live) return
      set(result.flatMap((row) => (row.status === 'fulfilled' ? [row.value] : [])))
      const failures = result.flatMap((row, i) =>
        row.status === 'rejected' ? [[rule, second][i]?.name + ' · ' + errorLabel(t, row.reason)] : [],
      )
      if (failures.length) fail(failures.join(' / '))
    }
    void Promise.resolve()
      .then(load)
      .catch((e) => {
        if (live) fail(errorLabel(t, e))
      })
      .finally(() => {
        if (live) busy(false)
      })
    return () => {
      live = false
    }
  }, [rule, second, minutes, version, t])
  const reports = sources.map((s) => diagnostics(s, t))
  const events = reports.flatMap((r) => r.events).sort((a, b) => a.at - b.at)
  return (
    <div className="home-content trace-analysis">
      <Period t={t} minutes={minutes} change={period} />
      {(choices.length > 0 || second) && (
        <label>
          {t('同时查看另一条规则', 'Compare with another rule')}
          <Choose
            label={t('对照规则', 'Compare rule')}
            value={second?.id ?? 'single:'}
            change={(id) => select(choices.find((r) => r.id === id))}
            options={[
              ['single:', t('只看当前规则', 'Only this rule')],
              ...choices.map((r): [string, string] => [r.id, r.name]),
            ]}
          />
        </label>
      )}
      {loading && <p role="status">{t('正在读取执行记录…', 'Loading activity…')}</p>}
      {error && (
        <p role="alert" className="warning">
          {error}
        </p>
      )}
      {reports.map((r, i) => (
        <div key={i} className="trace-report">
          <strong>{r.name}</strong>
          <p className="subtle">
            {r.events.length} {t('条记录', 'entries')}
            {typeof r.now === 'number' && typeof r.minutes === 'number'
              ? ' · ' + timestamp(r.now - r.minutes * 60000, t) + ' – ' + timestamp(r.now, t)
              : ''}
          </p>
          {r.alerts.map((message, j) => (
            <p key={j}>{message}</p>
          ))}
        </div>
      ))}
      {!!events.length && (
        <>
          <strong>{t('执行时间线', 'Activity timeline')}</strong>
          <p className="subtle">
            {t(
              '按中枢记录的时间排列。相邻事件不一定互相触发，收到回执也不能证明设备已切换状态。',
              'Ordered by hub time. Nearby events may be unrelated. A receipt alone does not confirm a state change.',
            )}
          </p>
          <Table
            t={t}
            headers={[t('时间', 'Time'), t('规则', 'Rule'), t('执行过程', 'Activity')]}
            items={events.map((e) => [timestamp(e.at, t), e.name, e.label])}
          />
        </>
      )}
      {reports.some((r) => r.states.length > 0) && (
        <>
          <strong>{t('当前条件和动作目标', 'Conditions and action targets now')}</strong>
          <p className="subtle">
            {t(
              '这些是本次读取的状态，不能用来推断之前为什么触发。',
              'These current values cannot explain a past trigger.',
            )}
          </p>
          {reports.map(
            (r, i) =>
              r.states.length > 0 && (
                <div key={i}>
                  {reports.length > 1 && <b>{r.name}</b>}
                  <Table
                    t={t}
                    headers={[t('卡片', 'Card'), t('现在', 'Now'), t('依据', 'Evidence')]}
                    items={r.states}
                  />
                </div>
              ),
          )}
        </>
      )}
      <Button variant="outline" size="sm" disabled={loading} onClick={() => refresh((n) => n + 1)}>
        {t('重新读取', 'Read again')}
      </Button>
    </div>
  )
}
