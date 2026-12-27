import { useState } from 'react'
import { ArrowRight, Clock3, Lightbulb, ListTree, Radio, TriangleAlert } from 'lucide-react'
import { motion } from 'motion/react'
import { Button } from '@/components/ui/button'
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs'
import { clock, grouped, pretty, type Action, type Comparison, type Draft, type Text } from '@/lib/model'

function keyFor(d: Draft, a: Action, t: Text) {
  if (d.example && a.did === 'lamp' && a.siid === 2 && a.piid === 1 && a.value === false)
    return t('关闭走廊灯', 'Turn off hallway light')
  const params = a.ins?.map((v) => v.piid + ' = ' + JSON.stringify(v.value)).join(', ')
  return [
    a.did,
    a.aiid ? t('执行动作', 'Action') : t('设置属性', 'Set property'),
    a.siid + '/' + (a.piid ?? a.aiid),
    a.piid ? '= ' + pretty(a.value) : params,
  ].join(' ')
}

export function Outcome({ draft: d, report: r, t }: { draft: Draft; report: Comparison; t: Text }) {
  const [take, setTake] = useState(15)
  const [version, setVersion] = useState<'before' | 'after'>('after')
  const s = d.scenario
  const span = s.untilMs
  const versions = ['before', 'after'] as const
  const name = {
    before: d.created ? t('初稿', 'Initial draft') : t('原规则', 'Original'),
    after: t('修改后', 'Edited'),
  }
  const warnings = Array.from(
    new Set(versions.flatMap((k) => r[k].warnings.map((w) => [w.node, w.code].filter(Boolean).join(' · ')))),
  )
  const delta = r.after.actions.length - r.before.actions.length
  const summary = !r.complete
    ? t('信息不足，暂时无法判断两版是否等效', 'Insufficient evidence for a comparison')
    : r.before.disabled && r.after.disabled
      ? t('两个版本都已停用', 'Both versions are disabled')
      : delta === 0
        ? r.changed
          ? t('执行顺序、时间或状态发生变化', 'Timing, order or state changed')
          : t('这个场景下没有差异', 'No differences in this scenario')
        : delta < 0
          ? t('预计少发 ' + -delta + ' 次指令', -delta + ' fewer command' + (delta === -1 ? '' : 's'))
          : t('预计多发 ' + delta + ' 次指令', delta + ' more command' + (delta === 1 ? '' : 's'))
  const events = s.events.map((e) => ({ at: e.at }))
  const rows = versions
    .flatMap((k) => r[k].actions.map((a) => ({ ...a, version: k })))
    .sort((a, b) => a.at - b.at)
  const logs = r[version].timeline
  const ticks = Array.from({ length: 6 }, (_, i) => Math.round((span * i) / 5))
  return (
    <motion.div
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.19 }}
      className="outcome"
    >
      <section className="timeline">
        <header>
          <div>
            <h2>{summary}</h2>
            <div className="subtle">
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
        <div className="lanes">
          <div className="axis-row">
            <span className="time-label">
              <Clock3 size={14} />
              {t('模拟时间', 'Local time')}
            </span>
            <div className="track">
              {ticks.map((v, i) => (
                <span key={i} className="tick" style={{ left: i * 20 + '%' }}>
                  {clock(s, v)}
                </span>
              ))}
            </div>
          </div>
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
                    const note = clock(s, e.at) + (e.count > 1 ? ' × ' + e.count : '')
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
                : t(
                    '部分节点缺少输入，或尚未支持。请核对下方记录。',
                    'Some cards need more data or are unsupported. Check the trace below.',
                  )}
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
          <table>
            <thead>
              <tr>
                <th>{t('时间', 'Time')}</th>
                <th>{t('版本', 'Version')}</th>
                <th>{t('操作', 'Action')}</th>
                <th>{t('卡片', 'Card')}</th>
              </tr>
            </thead>
            <tbody>
              {rows.slice(0, take).map((a, i) => (
                <tr key={i}>
                  <td className="mono">{a.time.replace(/\.000$/, '')}</td>
                  <td>
                    <span className={'version ' + a.version}>{name[a.version]}</span>
                  </td>
                  <td>{keyFor(d, a, t)}</td>
                  <td>
                    <code>{a.node}</code>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {rows.length === 0 && (
            <div className="empty">
              {t('这段时间内两版都没有发出指令。', 'There are no commands in this window.')}
            </div>
          )}
          {rows.length > take && (
            <Button size="sm" variant="outline" onClick={() => setTake(take + 50)}>
              {t('更多指令', 'More commands')}
            </Button>
          )}
        </TabsContent>
        <TabsContent value="trace">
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
          {logs.slice(0, take).map((e, i) => (
            <div className="log-line" key={i}>
              <span className="mono">{e.time.replace(/\.000$/, '')}</span>
              <span>
                {e.node} <small>{e.type}</small>
              </span>
              <ArrowRight size={13} />
              <code>
                {e.event}
                {e.detail != null ? ' · ' + (typeof e.detail === 'string' ? e.detail : pretty(e.detail)) : ''}
              </code>
            </div>
          ))}
          {!logs.length && <div className="empty">{t('尚未触发卡片', 'No card was triggered')}</div>}
          {logs.length > take && (
            <Button size="sm" variant="outline" onClick={() => setTake(take + 50)}>
              {t('查看更多', 'Show more')}
            </Button>
          )}
          {r[version].timelineTruncated && (
            <div className="warning">{t('记录较长，仅显示了一部分。', 'The trace is truncated.')}</div>
          )}
        </TabsContent>
      </Tabs>
    </motion.div>
  )
}
