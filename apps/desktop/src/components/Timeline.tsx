import { Table } from './Fields'
import { useState } from 'react'
import { ArrowRight, Clock3, Lightbulb, ListTree, Radio, TriangleAlert } from 'lucide-react'
import { motion } from 'motion/react'
import { Button } from '@/components/ui/button'
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs'
import { clock, grouped, type Action, type Comparison, type Draft, type Text } from '@/lib/model'
import {
  localTime,
  actionName,
  eventLabel,
  cardName,
  duration,
  traceText,
  warningLines,
  blankResult,
  type Labels,
} from '@/lib/rehearsalText'

export function Outcome({
  draft: d,
  report: r,
  t,
  labels,
}: {
  draft: Draft
  report: Comparison
  t: Text
  labels: Labels
}) {
  const keyFor = (a: Action) =>
    d.example && a.did === 'lamp' && a.value === false
      ? t('关闭走廊灯', 'Turn off hallway light')
      : actionName(a, labels)
  const single = JSON.stringify(d.before) === JSON.stringify(d.after)
  const [take, setTake] = useState(15)
  const [version, setVersion] = useState<'before' | 'after'>('after')
  const s = d.scenario
  const [fullView, setFullView] = useState(false)
  const full = Math.max(1, s.untilMs)
  const last = Math.max(
    s.events.at(-1)?.at ?? 0,
    r.before.actions.at(-1)?.at ?? 0,
    r.after.actions.at(-1)?.at ?? 0,
  )
  const canFocus = !d.example && last > 0 && last < full / 2 && last <= 50000 && full > 10000
  const focused = canFocus && !fullView
  const span = focused ? Math.max(10000, Math.ceil((last * 1.2) / 5000) * 5000) : full
  const displayTime = (a: Action | (typeof r.after.timeline)[number]) =>
    d.example ? a.time.replace(/\.000$/, '') : localTime(a.time, t)
  const versions = single ? (['after'] as const) : (['before', 'after'] as const)
  const name = {
    before: d.created ? t('初稿', 'Initial draft') : t('原规则', 'Original'),
    after: single ? t('预计执行', 'Expected') : t('修改后', 'Edited'),
  }
  const warnings = warningLines(r, d.before, d.after, labels)
  const title = (id: string, k: 'before' | 'after') => {
    if (d.example) {
      if (id === 'off') return t('关灯', 'Light off')
      if (id === 'motion') return t('有人经过', 'Motion detected')
    }
    return cardName(
      d[k].nodes.find((n) => n.id === id),
      labels,
    )
  }
  const delta = r.after.actions.length - r.before.actions.length
  const summary = single
    ? r.after.actions.length
      ? t('预计执行 ', 'Expected actions · ') + r.after.actions.length + t(' 个动作', '')
      : blankResult(r, t)
    : !r.complete
      ? t('预演还没跑完', 'The simulation is incomplete')
      : r.before.disabled && r.after.disabled
        ? t('两个版本都已停用', 'Both versions are disabled')
        : delta === 0
          ? r.changed
            ? t('执行顺序、时间或状态发生变化', 'Timing, order or state changed')
            : t('这个场景下没有差异', 'No differences in this scenario')
          : delta < 0
            ? t('预计少发 ' + -delta + ' 次指令', -delta + ' fewer command' + (delta === -1 ? '' : 's'))
            : t('预计多发 ' + delta + ' 次指令', delta + ' more command' + (delta === 1 ? '' : 's'))
  const lampOff =
    d.example &&
    r.complete &&
    r.after.actions.length === 1 &&
    r.after.actions[0].did === 'lamp' &&
    r.after.actions[0].value === false
      ? clock(s, r.after.actions[0].at)
      : undefined
  const events = s.events.map((e) => ({ at: e.at }))
  const rows = versions
    .flatMap((k) => r[k].actions.map((a) => ({ ...a, version: k })))
    .sort((a, b) => a.at - b.at)
  const logs = r[single ? 'after' : version].timeline
  const [fullLog, showFullLog] = useState(false)
  const press =
    single && labels.bindings && s.events.length === 1 && r.after.complete && r.after.actions.length === 1
      ? labels.bindings.find(
          (b) => b.whenOn.id === r.after.actions[0].node || b.whenOff.id === r.after.actions[0].node,
        )
      : undefined
  const header = [
    t('时间', 'Time'),
    ...(!single ? [t('版本', 'Version')] : []),
    t('操作', 'Action'),
    ...(d.example ? [t('卡片', 'Card')] : []),
  ]
  const ticks = s.untilMs === 0 ? [0] : Array.from({ length: 6 }, (_, i) => Math.round((span * i) / 5))
  return (
    <motion.div
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.19 }}
      className="outcome"
    >
      <section data-od-id="event-timeline" className="timeline">
        <header>
          <div>
            <h2>
              {lampOff
                ? t('走廊灯会在 ' + lampOff + ' 熄灭', 'Hallway light turns off at ' + lampOff)
                : summary}
            </h2>
            <div className="subtle">
              {lampOff && summary + ' · '}
              {t('只模拟指令，不会操作设备。', 'Simulation only. No device commands are sent.')}
            </div>
          </div>
          <div className="legend">
            <span>
              <i className="event-dot" />
              {t('触发', 'Trigger')}
            </span>
            <span>
              <i className="action-dot" />
              {t('指令', 'Command')}
            </span>
          </div>
        </header>
        {canFocus && (
          <button className="focus-range" aria-pressed={focused} onClick={() => setFullView(!fullView)}>
            {focused
              ? t('已放大前 ', 'Showing the first ') +
                duration(span, t) +
                t('，查看完整 ', ' · Show full ') +
                duration(full, t)
              : t('放大有动作的时间段', 'Focus on actions')}
          </button>
        )}
        <div className="lanes" data-rows={versions.length + Number(events.length > 0)}>
          <div className="axis-row">
            <span className="time-label">
              <Clock3 size={14} />
              {focused ? t('开始后', 'Elapsed') : t('模拟时间', 'Local time')}
            </span>
            <div className="track">
              {ticks.map((v, i) => (
                <span key={i} className="tick" style={{ left: i * 20 + '%' }}>
                  {focused ? (v === 0 ? t('开始', 'Start') : duration(v, t)) : clock(s, v)}
                </span>
              ))}
            </div>
          </div>
          {events.length > 0 && (
            <div className="lane event-lane">
              <div className="lane-title">
                <Radio size={15} />
                {t('输入事件', 'Events')}
                <b>{events.length}</b>
              </div>
              <div className="track">
                {events.slice(0, 200).map((e, i) => (
                  <i
                    key={i}
                    className="event-pin"
                    style={{ left: (e.at / span) * 100 + '%' }}
                    title={clock(s, e.at)}
                  />
                ))}
              </div>
            </div>
          )}
          {versions.map((k) => (
            <div className={'lane ' + k} key={k}>
              <div className="lane-title">
                {name[k]}
                <b>{r[k].actions.length}</b>
              </div>
              <div className="track">
                {grouped(r[k].actions)
                  .slice(0, 200)
                  .map((e, i, all) => {
                    const note =
                      (focused ? duration(e.at, t) : clock(s, e.at)) + (e.count > 1 ? ' × ' + e.count : '')
                    const space = (all[i + 1]?.at ?? span * 2) - e.at
                    const label = space / span > 0.14 && (i === 0 || (e.at - all[i - 1].at) / span > 0.14)
                    return (
                      <span
                        key={i}
                        className={'point ' + (e.at / span > 0.8 ? 'near-end' : '')}
                        style={{ left: (e.at / span) * 100 + '%' }}
                        title={note}
                      >
                        <i />
                        {label && <span>{note}</span>}
                      </span>
                    )
                  })}
                {r[k].actions.length === 0 && <span className="no-command">{t('无指令', 'None')}</span>}
              </div>
            </div>
          ))}
        </div>
        {(events.length > 200 || versions.some((k) => grouped(r[k].actions).length > 200)) && (
          <p className="subtle">
            {t('图中每行最多标出前 200 个时间点。', 'Each row plots up to 200 timestamps.')}
          </p>
        )}
        {(!r.complete || warnings.length > 0) && (
          <div className="warning">
            <TriangleAlert size={16} />
            <div>
              {!r.before.windowSufficient || !r.after.windowSufficient
                ? t(
                    '预演结束时仍有计时器在等待，请延长时间。',
                    'Timers are still running. Extend the scenario.',
                  )
                : t('请检查这些步骤', 'Check these steps.')}
              {warnings.slice(0, 6).map((x) => (
                <p key={x}>{x}</p>
              ))}
            </div>
          </div>
        )}
      </section>
      <Tabs defaultValue="commands" className="result-tabs" onValueChange={() => setTake(15)}>
        <TabsList variant="line">
          <TabsTrigger value="commands">
            <Lightbulb />
            {t('预计指令', 'Commands')}
          </TabsTrigger>
          <TabsTrigger value="trace">
            <ListTree />
            {t('执行过程', 'Trace')}
          </TabsTrigger>
        </TabsList>
        <TabsContent value="commands">
          <Table
            t={t}
            headers={header}
            empty={<div className="empty">{blankResult(r, t)}</div>}
            items={rows
              .slice(0, take)
              .map((a) => [
                <span className="mono">{displayTime(a)}</span>,
                ...(!single ? [<span className={'version ' + a.version}>{name[a.version]}</span>] : []),
                keyFor(a),
                ...(d.example ? [title(a.node, a.version)] : []),
              ])}
          />
          {rows.length > take && (
            <Button size="sm" variant="outline" onClick={() => setTake(take + 50)}>
              {t('更多指令', 'More commands')}
            </Button>
          )}
        </TabsContent>
        <TabsContent value="trace">
          {!single && (
            <div className="trace-toggle">
              {versions.map((k) => (
                <Button
                  key={k}
                  size="sm"
                  variant={k === version ? 'secondary' : 'ghost'}
                  aria-pressed={k === version}
                  onClick={() => {
                    setTake(15)
                    setVersion(k)
                  }}
                >
                  {name[k]}
                </Button>
              ))}
            </div>
          )}
          {press && (
            <>
              <div className="log-line">
                <span className="mono">{displayTime(r.after.actions[0])}</span>
                <span>
                  {eventLabel(press.event, labels)} ·{' '}
                  {press.whenOn.id === r.after.actions[0].node
                    ? t('原本开着', 'Was on')
                    : t('原本关着', 'Was off')}
                </span>
                <ArrowRight size={13} />
                <span>{actionName(r.after.actions[0], labels)}</span>
              </div>
              <Button variant="ghost" size="sm" aria-expanded={fullLog} onClick={() => showFullLog(!fullLog)}>
                {fullLog ? t('收起详细步骤', 'Hide steps') : t('展开详细步骤', 'Show all steps')}
              </Button>
            </>
          )}
          {(!press || fullLog) &&
            logs.slice(0, take).map((e, i) => (
              <div className="log-line" key={i}>
                <span className="mono">{displayTime(e)}</span>
                <span>{title(e.node, single ? 'after' : version)}</span>
                <ArrowRight size={13} />
                <span>{traceText(e, s, t)}</span>
              </div>
            ))}
          {!logs.length && <div className="empty">{t('尚未触发卡片', 'No card was triggered')}</div>}
          {(!press || fullLog) && logs.length > take && (
            <Button size="sm" variant="outline" onClick={() => setTake(take + 50)}>
              {t('查看更多', 'Show more')}
            </Button>
          )}
          {r[single ? 'after' : version].timelineTruncated && (
            <div className="warning">{t('记录较长，仅显示了一部分。', 'The trace is truncated.')}</div>
          )}
        </TabsContent>
      </Tabs>
    </motion.div>
  )
}
