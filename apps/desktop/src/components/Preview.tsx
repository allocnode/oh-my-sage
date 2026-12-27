import { useState, useRef, useEffect } from 'react'
import { Braces, Download, Play, RotateCcw, Upload, MessageCircle, Clock3 } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Choose, Sheet } from './Fields'
import { Outcome } from './Timeline'
import { native } from '@/lib/native'
import {
  example,
  delay,
  draftFrom,
  pretty,
  parseGraph,
  parseScenario,
  mins,
  maxBytes,
  errorLabel,
  type Draft,
  type Text,
  type Comparison,
} from '@/lib/model'

export function Preview({
  d,
  t,
  change,
  replace,
  discuss,
}: {
  d: Draft
  t: Text
  change: (v: Draft) => void
  replace: (v: Draft) => void
  discuss: () => void
}) {
  const file = useRef<HTMLInputElement>(null)
  const [edit, setEdit] = useState('')
  const [result, setResult] = useState<Comparison>()
  const [error, setError] = useState('')
  const [attempt, run] = useState(0)
  const [which, select] = useState('')
  const timers = d.after.nodes.filter((n) => n.type === 'delay')
  const card = timers.find((c) => c.id === which) ?? timers[0]
  const original = d.before.nodes.find((n) => n.id === card?.id)
  const s = d.scenario
  const inputs = d.after.nodes.filter((n) =>
    ['deviceInput', 'varChange', 'alarmClock', 'onLoad'].includes(n.type),
  )
  const [trigger, pick] = useState('')
  const source = inputs.find((c) => c.id === trigger) ?? inputs[0]
  const [again, repeat] = useState('3')
  const direct = s.events.some((e) => e.node)
  useEffect(() => {
    let alive = true
    setResult(undefined)
    setError('')
    const timer = setTimeout(() => {
      native
        .compare(d)
        .then((data) => {
          if (alive) setResult(data)
        })
        .catch((e) => {
          if (alive) setError(errorLabel(t, e))
        })
    }, 200)
    return () => {
      alive = false
      clearTimeout(timer)
    }
  }, [d, attempt, t])
  async function load(f: File) {
    try {
      if (f.size > maxBytes) throw Error('too_large')
      replace(draftFrom(JSON.parse(await f.text()), f.name))
    } catch (e) {
      toast.error(errorLabel(t, e))
    }
  }
  function apply() {
    try {
      if (new Blob([edit]).size > maxBytes) throw Error('too_large')
      const v = JSON.parse(edit)
      const after = parseGraph(v.after),
        scenario = parseScenario(v.scenario)
      change({ ...d, after, scenario, example: false })
      setEdit('')
    } catch (e) {
      toast.error(errorLabel(t, e))
    }
  }
  function pulse() {
    const at = Number(again) * mins
    if (!source || !again || !Number.isSafeInteger(at) || at < 0 || at > s.untilMs) {
      toast.error(errorLabel(t, 'invalid_scenario'))
      return
    }
    const events = [{ at: 0, node: source.id }]
    if (at) events.push({ at, node: source.id })
    change({ ...d, scenario: { ...s, events } })
  }
  return (
    <div className="page">
      <div className="top-actions">
        <span className="tag">
          {d.example
            ? t('内置示例', 'Example')
            : d.created
              ? t('新建草稿', 'New draft')
              : t('本地草稿', 'Local draft')}
        </span>
        <span className="spacer" />
        <input
          hidden
          ref={file}
          type="file"
          accept=".json,application/json"
          onChange={(e) => {
            const f = e.target.files?.[0]
            if (f) void load(f)
            e.target.value = ''
          }}
        />
        <Button variant="ghost" size="sm" onClick={() => file.current?.click()}>
          <Upload />
          {t('导入', 'Import')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          onClick={() =>
            native
              .save(pretty({ ...d, format: 'oh-my-sage/preview-1' }))
              .then((ok) => {
                if (ok) toast.success(t('草稿已保存', 'Draft saved'))
              })
              .catch((e) => toast.error(errorLabel(t, e)))
          }
        >
          <Download />
          {t('另存为', 'Save as')}
        </Button>
        <Button variant="outline" size="sm" onClick={discuss}>
          <MessageCircle />
          {t('在对话中讨论', 'Discuss')}
        </Button>
      </div>
      <h1>{d.title}</h1>
      <p className="subtle">
        {d.example
          ? t(
              '23:59 和 00:02 各有人经过一次。改一改延时，看看灯会在什么时候熄灭。',
              'Someone walks past at 23:59 and 00:02. Adjust the delay to see when the light turns off.',
            )
          : t(
              '对比同一组事件下两版规则的执行情况，修改只留在草稿里。',
              'Compare both versions with the same events. Changes stay in this draft.',
            )}
      </p>
      <div className="controls">
        {timers.length > 1 && (
          <Choose
            label={t('延时卡片', 'Delay card')}
            value={card.id}
            options={timers.map((n) => [n.id, n.id])}
            change={select}
          />
        )}
        {card && (
          <label className="inline-control">
            <Clock3 size={16} />
            {t('延时', 'Delay')}
            {original && <span className="subtle">{Number(original.props?.timeout ?? 0) / 1000}s →</span>}
            <Input
              aria-label={t('新延时（秒）', 'New delay in seconds')}
              type="number"
              min={0}
              max={2678400}
              step="any"
              key={card.id + ':' + String(card.props?.timeout)}
              defaultValue={Number(card.props?.timeout ?? 0) / 1000}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.currentTarget.blur()
              }}
              onBlur={(e) => {
                const ms = Math.round(e.target.valueAsNumber * 1000)
                if (!Number.isSafeInteger(ms) || !e.target.validity.valid) {
                  e.currentTarget.value = String(Number(card.props?.timeout ?? 0) / 1000)
                  return
                }
                if (ms !== card.props?.timeout) change({ ...d, after: delay(d.after, card.id, ms) })
              }}
            />
            {t('秒', 's')}
          </label>
        )}
        <span className="spacer" />
        <Button
          size="sm"
          variant="ghost"
          title={t('重置修改', 'Reset changes')}
          onClick={() => change(d.example ? example(t) : { ...d, after: structuredClone(d.before) })}
        >
          <RotateCcw />
          {t('重置', 'Reset')}
        </Button>
        <Button size="sm" variant="outline" onClick={() => setEdit(pretty({ after: d.after, scenario: s }))}>
          <Braces />
          {t('编辑场景', 'Edit scenario')}
        </Button>
        <Button size="sm" onClick={() => run((v) => v + 1)}>
          <Play />
          {t('预演', 'Run')}
        </Button>
      </div>
      {!d.example && source && (
        <div className="controls compact">
          <Choose
            label={t('触发入口', 'Trigger')}
            value={source.id}
            options={inputs.map((n) => [n.id, n.id])}
            change={pick}
          />
          <label className="inline-control">
            {t('间隔', 'Repeat after')}
            <Input type="number" min="0" value={again} onChange={(e) => repeat(e.target.value)} />
            {t('分钟', 'min')}
          </label>
          <Button size="sm" variant="outline" onClick={pulse}>
            {t('替换为测试事件', 'Replace events')}
          </Button>
        </div>
      )}
      {direct && (
        <p className="warning">
          {t(
            '测试事件从选中的卡片直接发出，跳过该卡片的触发条件。',
            'Injected events bypass the selected trigger’s checks.',
          )}
        </p>
      )}
      {s.events.length === 0 && (
        <p className="subtle">
          {t(
            '尚未设置外部事件。定时规则仍可运行，其他规则请添加触发事件。',
            'No external events. For non-scheduled rules, add a trigger.',
          )}
        </p>
      )}
      {error ? (
        <div role="alert" className="warning">
          {error}
        </div>
      ) : result ? (
        <Outcome draft={d} report={result} t={t} />
      ) : (
        <div className="empty">{t('正在本机预演…', 'Simulating locally…')}</div>
      )}
      {!d.example && (
        <Button variant="link" onClick={() => replace(example(t))}>
          {t('载入走廊灯示例', 'Load hallway example')}
        </Button>
      )}
      {edit !== '' && (
        <Sheet
          wide
          title={t('编辑草稿和场景', 'Edit draft and scenario')}
          description={t(
            'after 为修改后的规则。scenario 中的 at 和 untilMs 均以毫秒计，事件按时间排列。',
            'Edit the candidate graph under after. Use milliseconds for at and untilMs, in chronological order.',
          )}
          close={() => setEdit('')}
        >
          <textarea
            className="editor"
            aria-label="JSON"
            spellCheck={false}
            value={edit}
            onChange={(e) => setEdit(e.target.value || ' ')}
          />
          <div className="end">
            <Button onClick={apply}>{t('应用并预演', 'Apply and simulate')}</Button>
          </div>
        </Sheet>
      )}
    </div>
  )
}
