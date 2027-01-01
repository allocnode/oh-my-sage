import { useEffect, useMemo, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Play, ChevronLeft } from 'lucide-react'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Sheet } from './Fields'
import { StartingStates, WindowFields } from './RehearsalFields'
import { RehearsalEvents } from './RehearsalEvents'
import { native } from '@/lib/native'
import {
  clock,
  parseGraph,
  type Rule,
  type Draft,
  type Graph,
  type Scenario,
  type Text,
  type Action,
  type Entry,
} from '@/lib/model'
import { sampleRule, inputsFor, deviceIds, sampledScenario, type Snapshot } from '@/lib/rehearsal'
import { cardName, actionName, explanation, traceText } from '@/lib/rehearsalText'
import { object } from '@/lib/home'
import './joint.css'

type Origin = { ruleId: string; ruleName: string }
type JointResult = {
  complete: boolean
  windowSufficient: boolean
  feedbackCount: number
  timelineTruncated: boolean
  actions: (Action & Origin)[]
  timeline: (Entry & Origin)[]
  warnings: (Origin & { node: string; code: string })[]
  rules: { id: string; name: string; disabled: boolean; actionCount: number }[]
}

function Playground({
  graphs,
  snap,
  t,
  initial,
  back,
}: {
  graphs: Graph[]
  snap: Snapshot
  t: Text
  initial: Scenario
  back: () => void
}) {
  const [s, change] = useState(initial)
  const [index, focus] = useState(0)
  const [result, set] = useState<JointResult>()
  const [running, busy] = useState(false)
  const [error, fail] = useState('')
  const [count, more] = useState(40)
  const fields = useMemo(() => graphs.map((g) => inputsFor(g, g)), [graphs])
  const g = graphs[index]
  const c = { t, snap, inputs: fields[index] }
  const currentId = g.id!
  const active = (e: Scenario['events'][number]) => (e.ruleId ?? graphs[0].id) === currentId
  const local = {
    ...s,
    initial: {
      ...object(s.initial),
      registers: index ? object(s.ruleRegisters)[currentId] : object(s.initial).registers,
    },
    events: s.events.filter(active),
  }
  const edit = (v: Scenario) => {
    const initial = { ...object(v.initial) }
    const ruleRegisters = { ...object(s.ruleRegisters) }
    if (index) {
      ruleRegisters[currentId] = initial.registers ?? {}
      initial.registers = object(s.initial).registers ?? {}
    }
    const kept = new Set(v.events)
    const previous = new Set(s.events)
    const events = [
      ...s.events.filter((e) => !active(e) || kept.has(e)),
      ...v.events.filter((e) => !previous.has(e)).map((e) => ({ ...e, ruleId: currentId })),
    ].sort((a, b) => a.at - b.at)
    update({ ...v, initial, ruleRegisters, events })
  }
  function update(v: Scenario) {
    change(v)
    set(undefined)
    fail('')
  }
  const lookup = (r: Origin) => graphs.find((x) => x.id === r.ruleId)
  function describe(row: Origin & { node: string }) {
    const graph = lookup(row)
    return cardName(
      graph?.nodes.find((x) => x.id === row.node),
      { t, snap, inputs: fields[graphs.indexOf(graph!)] ?? c.inputs },
    )
  }
  async function run() {
    busy(true)
    fail('')
    more(40)
    set(undefined)
    try {
      const sampled = fields.reduce((v, f) => sampledScenario(v, f, snap), s)
      // Card IDs are local to a rule. Property, variable and online changes are shared.
      const scenario = {
        ...sampled,
        events: sampled.events.map(({ ruleId, ...e }) => (e.node && ruleId ? { ...e, ruleId } : e)),
      }
      set(await invoke<JointResult>('joint_rehearsal', { graphs, scenario }))
    } catch (e) {
      fail(
        e === 'busy'
          ? t('上一轮还在运行，请稍后再试。', 'Another rehearsal is running. Try again shortly.')
          : t(
              '无法完成这组预演。请检查触发时间和所选规则，或减少规则数量。',
              'Check event times or try fewer rules.',
            ),
      )
    } finally {
      busy(false)
    }
  }
  return (
    <div className="joint">
      <div className="joint-bar">
        <Button variant="ghost" size="sm" onClick={back}>
          <ChevronLeft />
          {t('重选规则', 'Reselect')}
        </Button>
        <span>
          {graphs.length} {t('条规则', 'rules')} · {s.events.length} {t('个变化', 'events')}
        </span>
        <Button size="sm" onClick={run} disabled={running}>
          <Play />
          {running ? t('正在预演…', 'Running…') : t('开始预演', 'Run')}
        </Button>
      </div>
      <fieldset disabled={running}>
        <div className="joint-pills">
          {graphs.map((x, i) => (
            <button type="button" aria-pressed={i === index} key={x.id} onClick={() => focus(i)}>
              {x.cfg?.userData?.name || x.id}
            </button>
          ))}
        </div>
        <div key={currentId}>
          <StartingStates scenario={local} c={c} change={edit} required={new Set()} loading={false} />
          <RehearsalEvents g={g} c={c} s={local} change={edit} />
        </div>
        <details>
          <summary>
            {t('预演时间', 'Time window')} · {s.start} – {clock(s, s.untilMs)}
          </summary>
          <WindowFields s={s} t={t} change={update} />
        </details>
      </fieldset>
      {error && (
        <p role="alert" className="warning">
          {error}
        </p>
      )}
      {result && (
        <section aria-live="polite">
          <h3>
            {t('预计执行', 'Predicted actions')} · {result.actions.length}
          </h3>
          <p>{result.rules.map((r) => r.name + ' × ' + r.actionCount).join(' · ')}</p>
          {!result.complete && (
            <p className="warning">
              {t(
                '有些步骤没能模拟，以下只列出已算出的结果。',
                'Some steps could not be simulated. Results are partial.',
              )}
            </p>
          )}
          {!result.windowSufficient && (
            <p>{t('还有计时未结束，可以延长预演时间。', 'Extend the window for pending timers.')}</p>
          )}
          {result.warnings.slice(0, 12).map((w, i) => (
            <p key={i}>
              {w.ruleName} · {describe(w)} ·{' '}
              {w.code === 'feedback_cycle' || w.code === 'feedback_limit'
                ? t('规则反复触发，已停止预演', 'Repeated triggers stopped the rehearsal')
                : explanation(w.code, t)}
            </p>
          ))}
          {!result.actions.length && result.complete && (
            <p>
              {t(
                '这段时间没有模拟出设备动作。可以选一条规则，添加一个变化后重试。',
                'No device actions in this window. Add a test event and try again.',
              )}
            </p>
          )}
          <ol>
            {result.actions.slice(0, count).map((a, i) => (
              <li key={i}>
                <time>{clock(s, a.at)}</time>
                <div>
                  <strong>{a.ruleName}</strong>
                  <div>
                    {actionName(a, { t, snap, inputs: fields[graphs.indexOf(lookup(a)!)] ?? c.inputs })}
                  </div>
                </div>
              </li>
            ))}
          </ol>
          <details>
            <summary>
              {t('执行过程', 'Trace')} · {result.timeline.length}
            </summary>
            <ol>
              {result.timeline.slice(0, count).map((e, i) => (
                <li key={i}>
                  <time>{clock(s, e.at)}</time>
                  <div>
                    <strong>{e.ruleName}</strong>
                    <div>
                      {describe(e)} · {traceText(e, s, t)}
                    </div>
                  </div>
                </li>
              ))}
            </ol>
            {result.timelineTruncated && <p>{t('步骤过多，仅显示部分记录。', 'Trace truncated.')}</p>}
          </details>
          {Math.max(result.timeline.length, result.actions.length) > count && (
            <Button variant="outline" onClick={() => more(count + 80)}>
              {t('显示更多步骤', 'Show more')}
            </Button>
          )}
        </section>
      )}
    </div>
  )
}

export function JointRehearsal({ d, t, close }: { d: Draft; t: Text; close: () => void }) {
  const [rows, setRows] = useState<Rule[]>()
  const [ids, choose] = useState<string[]>([])
  const [attempt, retry] = useState(0)
  const [query, filter] = useState('')
  const [error, fail] = useState('')
  const [loading, prepare] = useState(false)
  const [ready, show] = useState<{ graphs: Graph[]; snap: Snapshot }>()
  useEffect(() => {
    let alive = true
    fail('')
    native
      .rules()
      .then(({ graphs }) => {
        if (alive) setRows(graphs.filter((r) => r.enable && r.id !== d.after.id && r.id !== d.before.id))
      })
      .catch(() => {
        if (alive) fail(t('读取规则失败，请检查家庭服务。', 'Could not load rules. Check the home service.'))
      })
    return () => {
      alive = false
    }
  }, [attempt, d.after.id, d.before.id])
  useEffect(() => {
    if (!loading) return
    let alive = true
    async function load() {
      const graphs: Graph[] = [
        {
          ...d.after,
          id: d.after.id || 'local-draft',
          cfg: { ...d.after.cfg, enable: true, userData: { ...d.after.cfg?.userData, name: d.title } },
        },
      ]
      for (const id of ids) {
        if (!alive) return
        const g = parseGraph(await native.graph(id))
        if (g.id !== id || g.cfg?.enable === false) throw Error()
        graphs.push(g)
      }
      if (!alive) return
      const all = { nodes: graphs.flatMap((g) => g.nodes) }
      if (all.nodes.length > 2048) throw Error('size')
      const fields = inputsFor(all, all)
      const snap = await sampleRule(fields, deviceIds(...graphs), () => alive)
      if (alive) show({ graphs, snap })
    }
    void load()
      .catch((e) => {
        if (alive)
          fail(
            e?.message === 'size'
              ? t('卡片合计超过 2048 张，请减少规则。', 'Select fewer rules (2048 cards maximum).')
              : t(
                  '有规则读取失败或已停用。请重新选择。',
                  'A rule changed or could not be loaded. Reselect rules.',
                ),
          )
      })
      .finally(() => {
        if (alive) prepare(false)
      })
    return () => {
      alive = false
    }
  }, [loading, ids, d.after, d.title])
  return (
    <Sheet
      wide
      title={t('联合预演', 'Run together')}
      description={t(
        '假设设备会按指令更新状态，再看哪些规则被触发。只做模拟，不操作设备。',
        'Assume devices report each change and follow the triggers. No devices will be controlled.',
      )}
      close={close}
    >
      {ready ? (
        <Playground {...ready} initial={d.scenario} t={t} back={() => show(undefined)} />
      ) : (
        <div className="joint">
          <strong>
            {d.title} · {t('当前草稿', 'Current draft')}
            {d.after.cfg?.enable === false && t('（仅在预演中启用）', ' (enabled for this rehearsal only)')}
          </strong>
          <Input
            disabled={loading}
            placeholder={t('搜索要一起测试的规则', 'Find enabled rules')}
            value={query}
            onChange={(e) => filter(e.target.value)}
          />
          <div className="joint-list">
            {rows
              ?.filter((r) => r.name.toLowerCase().includes(query.trim().toLowerCase()))
              .map((r) => (
                <label key={r.id}>
                  <input
                    type="checkbox"
                    checked={ids.includes(r.id)}
                    disabled={loading || (!ids.includes(r.id) && ids.length >= 63)}
                    onChange={(e) =>
                      choose(e.target.checked ? [...ids, r.id] : ids.filter((id) => id !== r.id))
                    }
                  />
                  {r.name || r.id}
                </label>
              ))}
            {rows?.length === 0 && <p>{t('没有其他已启用的规则。', 'No other enabled rules.')}</p>}
            {!rows && !error && t('正在读取规则…', 'Reading rules…')}
          </div>
          {error && (
            <p className="warning" role="alert">
              {error}{' '}
              <button
                onClick={() => {
                  choose([])
                  retry(attempt + 1)
                }}
              >
                {t('刷新', 'Reload')}
              </button>
            </p>
          )}
          <Button
            disabled={loading || !ids.length}
            onClick={() => {
              fail('')
              prepare(true)
            }}
          >
            {loading
              ? t('正在读取卡片和设备状态…', 'Loading cards and states…')
              : t('设置模拟场景', 'Set up scenario') + ' · ' + (ids.length + 1)}
          </Button>
        </div>
      )}
    </Sheet>
  )
}
