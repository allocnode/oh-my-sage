import { JointRehearsal } from './JointRehearsal'
import { useState, useRef } from 'react'
import { useRehearsal } from '@/lib/useRehearsal'
import { readableNote } from '@/lib/rehearsalText'
import { isHubRule, toggleBindings } from '@/lib/rehearsal'
import { PropertyChoices } from './PropertyChoices'
import { GeekFlow } from './GeekFlow'
import { RehearsalPanel } from './RehearsalPanel'
import './rehearsal.css'
import { Braces, Download, Play, RotateCcw, Upload, MessageCircle, Clock3, ArrowLeft } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Sheet } from './Fields'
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
  maxBundleBytes,
  serializeDraft,
  errorLabel,
  type Draft,
  type Text,
} from '@/lib/model'

export function Preview({
  d,
  t,
  change,
  replace,
  discuss,
  connection,
  back,
}: {
  connection?: string
  back?: () => void
  d: Draft
  t: Text
  change: (v: Draft) => void
  replace: (v: Draft) => void
  discuss: () => void
}) {
  const file = useRef<HTMLInputElement>(null)
  const [joint, setJoint] = useState(false)
  const [pane, setPane] = useState(0)
  const [edit, setEdit] = useState('')
  const { inputs, snapshot, view, result, error, loading, run, reload } = useRehearsal(d, connection)
  const c = { inputs, snap: snapshot, t, note: readableNote(d.after), bindings: toggleBindings(d.after) }
  const card = d.after.nodes.find((n) => n.type === 'delay')
  const original = d.before.nodes.find((n) => n.id === card?.id)
  const s = d.scenario
  const reset = () =>
    change(
      d.example
        ? example(t)
        : { ...d, after: structuredClone(d.before), scenario: d.initialScenario ?? d.scenario },
    )
  function advanced() {
    setEdit(pretty({ after: d.after, scenario: s }))
  }
  async function load(f: File) {
    try {
      if (f.size > maxBundleBytes) throw Error('too_large')
      replace(draftFrom(JSON.parse(await f.text()), f.name))
    } catch (e) {
      toast.error(errorLabel(t, e))
    }
  }
  function apply() {
    try {
      if (new Blob([edit]).size > maxBundleBytes) throw Error('too_large')
      const v = JSON.parse(edit)
      const after = parseGraph(v.after),
        scenario = parseScenario(v.scenario)
      change({ ...d, after, scenario, example: false, initialScenario: d.initialScenario ?? d.scenario })
      setEdit('')
    } catch (e) {
      toast.error(errorLabel(t, e))
    }
  }
  return (
    <div className={'page simulator' + (!d.example ? ' geek-preview' : '')} data-od-id="simulation">
      <div className="top-actions">
        {!d.example && back && (
          <button className="rule-back" onClick={back}>
            <ArrowLeft size={16} />
            {t('自动化', 'Automations')}
          </button>
        )}
        <span className="tag">
          {d.example
            ? t('内置示例', 'Example')
            : isHubRule(d)
              ? t('米家极客版', 'Geek mode')
              : d.created
                ? t('新建草稿', 'New draft')
                : t('本地草稿', 'Local draft')}
        </span>
        <span className="spacer" />
        {connection && !d.example && (
          <Button size="sm" variant="outline" disabled={loading} onClick={() => setJoint(true)}>
            {t('联合预演', 'Run together')}
          </Button>
        )}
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
        <Button
          title={t('导入', 'Import')}
          aria-label={t('导入', 'Import')}
          variant="ghost"
          size="sm"
          onClick={() => file.current?.click()}
        >
          <Upload />
          <span>{t('导入', 'Import')}</span>
        </Button>
        <Button
          title={t('另存为', 'Save as')}
          aria-label={t('另存为', 'Save as')}
          variant="ghost"
          size="sm"
          onClick={() =>
            native
              .save(serializeDraft(view))
              .then((ok) => {
                if (ok) toast.success(t('草稿已保存', 'Draft saved'))
              })
              .catch((e) => toast.error(errorLabel(t, e)))
          }
        >
          <Download />
          <span>{t('另存为', 'Save as')}</span>
        </Button>
        <Button
          title={t('在对话中讨论', 'Discuss')}
          aria-label={t('在对话中讨论', 'Discuss')}
          variant="outline"
          size="sm"
          onClick={discuss}
        >
          <MessageCircle />
          <span>{t('在对话中讨论', 'Discuss')}</span>
        </Button>
      </div>
      {d.example ? (
        <>
          <h1>{d.title}</h1>
          <p className="subtle">
            {t(
              '23:59 和 00:02 各有人经过一次。改一改延时，看看灯会在什么时候熄灭。',
              'Someone walks past at 23:59 and 00:02. Adjust the delay to see when the light turns off.',
            )}
          </p>
          <div className="controls run-controls">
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
            {card && (
              <div className="quick-delays" role="group" aria-label={t('常用延时', 'Delay presets')}>
                {[1, 3, 5, 10].map((minutes) => (
                  <button
                    key={minutes}
                    aria-pressed={Number(card.props?.timeout) === minutes * mins}
                    onClick={() => change({ ...d, after: delay(d.after, card.id, minutes * mins) })}
                  >
                    {minutes}
                    {t(' 分钟', ' min')}
                  </button>
                ))}
              </div>
            )}
            <span className="spacer" />
            <Button size="sm" variant="ghost" onClick={reset}>
              <RotateCcw />
              {t('重置', 'Reset')}
            </Button>
            <Button size="sm" variant="outline" onClick={advanced}>
              <Braces />
              {t('编辑场景', 'Edit scenario')}
            </Button>
            <Button size="sm" onClick={run}>
              <Play />
              {t('预演', 'Run')}
            </Button>
          </div>
          {error ? (
            <div role="alert" className="warning">
              {errorLabel(t, error)}
            </div>
          ) : result ? (
            <Outcome draft={view} report={result} labels={c} t={t} />
          ) : (
            <div className="empty">{t('正在本机预演…', 'Simulating locally…')}</div>
          )}
        </>
      ) : (
        <>
          <div className="rule-heading">
            <h1>{d.title.replace(/_+/g, ' · ')}</h1>
            <div className="rule-utils">
              <Button size="sm" variant="ghost" onClick={reset}>
                <RotateCcw />
                {t('重置', 'Reset')}
              </Button>
              <Button size="sm" variant="outline" onClick={advanced}>
                <Braces />
                {t('高级编辑', 'Advanced')}
              </Button>
            </div>
          </div>
          <div className="rule-tabs">
            <PropertyChoices
              label={t('查看内容', 'View')}
              labels={[t('规则卡片', 'Rule cards'), t('模拟场景', 'Scenario')]}
              selected={pane}
              change={setPane}
            />
          </div>
          <div className="rehearsal-workbench" data-pane={pane}>
            <GeekFlow key={d.before.id ?? d.title} d={d} c={c} change={change} />
            <RehearsalPanel
              d={d}
              c={c}
              view={view}
              result={result}
              loading={loading}
              error={error ? errorLabel(t, error) : undefined}
              run={run}
              read={connection ? reload : undefined}
              change={(scenario) =>
                change({ ...d, scenario, initialScenario: d.initialScenario ?? d.scenario })
              }
            />
          </div>
          <Button variant="link" onClick={() => replace(example(t))}>
            {t('载入走廊灯示例', 'Load hallway example')}
          </Button>
        </>
      )}
      {joint && connection && <JointRehearsal key={connection} d={d} t={t} close={() => setJoint(false)} />}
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
