import { useMemo, useRef, useState } from 'react'
import {
  ArrowDown,
  ArrowUp,
  Bell,
  ChevronDown,
  CirclePlay,
  Clock3,
  Copy,
  Fingerprint,
  House,
  MousePointerClick,
  Pencil,
  Plus,
  Trash2,
  X,
  Zap,
} from 'lucide-react'
import type { Text } from '@/lib/model'
import type { Catalog, MobileEdit, MobileList, MobileScene, MobileStep } from '@/lib/mobileScenes'
import {
  action,
  matchCard,
  buildIndex,
  deviceKey,
  groupSteps,
  deviceCount,
  makeRows,
  stepLabel,
  type SceneIndex,
  type StepRow,
} from '@/lib/sceneCards'
import { DeviceArt } from './DeviceArt'
import { Sheet } from './Fields'
import { ScenePicker, type Pick } from './ScenePicker'
import { Button } from './ui/button'
import { Dialog, DialogContent, DialogTitle, DialogDescription } from './ui/dialog'
import { Input } from './ui/input'
import { Switch } from './ui/switch'
import { AutomationStage } from './AutomationStage'

type Props = {
  t: Text
  list: MobileList
  scene?: MobileScene
  copy?: boolean
  close: () => void
  save: (payload: MobileEdit) => void
  busy: boolean
  error: string
  catalog?: Catalog
  reload?: () => void
}

const newSequence = (rows: StepRow[]) => Math.max(0, ...rows.map((r) => r.key + 1))
const labels = (step: MobileStep, items: SceneIndex, t: Text, trigger = false) =>
  [step.device, stepLabel(step, items, t, trigger), step.text].filter(Boolean).join(' · ')

export function MobileEditor({
  t,
  scene: initial,
  list: current,
  copy,
  close,
  save,
  busy,
  error,
  catalog,
  reload,
}: Props) {
  // Keep the original snapshot and revision through background refreshes.
  const [{ scene, list }] = useState({ scene: initial, list: current })
  const creating = !scene || !!copy
  const [name, setName] = useState(scene ? scene.name + (copy ? t(' 副本', ' copy') : '') : '')
  const [enabled, setEnabled] = useState(false)
  const [donor, borrow] = useState<MobileScene>()
  const daily = scene?.triggers.length === 1 ? scene.triggers[0].time : undefined
  const [when, setWhen] = useState<'daily' | 'manual' | 'device' | 'reuse' | 'empty'>(
    scene?.manual ? 'manual' : daily ? 'daily' : scene ? 'device' : 'empty',
  )
  const [time, setTime] = useState(daily ?? '08:00')
  const [rows, setRows] = useState(() => makeRows(scene?.actions))
  const [triggers, setTriggers] = useState(() => makeRows(when === 'device' ? scene?.triggers : []))
  const sequence = useRef(newSequence(rows))
  const [picker, goto] = useState<Pick>()
  const pane = picker ?? { kind: 'actions' }
  const scroll = useRef<HTMLDivElement>(null)
  const manuals = list.scenes.filter((s) => s.manual && (creating || s.id !== scene?.id))
  const automations = list.scenes.filter((s) => !s.manual && s.triggers.length)
  const items = useMemo(() => buildIndex(list, catalog, t), [list, catalog, t])
  const hasTime = when === 'daily'
  const timeChanged = hasTime && time !== daily
  const actions = rows.map((row) => action(row, scene?.actions))
  const changed =
    rows.length !== scene?.actions.length ||
    actions.some((a, i) => a.index !== i || Object.keys(a).length > 1)
  const triggerChanged =
    when === 'device' &&
    (triggers.length !== scene?.triggers.length || triggers.some((r, i) => r.index !== i || r.choice))
  const valid =
    !!name.trim() &&
    name.trim().length <= 64 &&
    when !== 'empty' &&
    (!hasTime || !!time) &&
    (when !== 'device' || (triggers.length > 0 && (!triggerChanged || triggers.length <= 50))) &&
    (!changed ||
      (rows.length > 0 &&
        rows.length <= 50 &&
        actions.every((a) => !('text' in a) || (a.title && a.text)))) &&
    (creating || name.trim() !== scene.name || changed || timeChanged || triggerChanged)
  const title = copy
    ? t('复制自动化', 'Copy automation')
    : scene
      ? t('编辑自动化', 'Edit automation')
      : t('新建自动化', 'New automation')
  const home = list.homes.find((h) => h.id === list.home)?.name
  const details = [home, t('手机米家 App', 'Xiaomi Home app')].filter(Boolean).join(' · ')
  const summary = (label: string, steps: MobileStep[] | undefined, trigger = false) =>
    steps?.length ? (
      <div className="scene-summary">
        <h3>{label}</h3>
        {steps.map((step, i) => (
          <p key={i}>{labels(step, items, t, trigger)}</p>
        ))}
      </div>
    ) : null

  function apply(next: Omit<StepRow, 'key'>[]) {
    const { edit } = pane
    if (pane.kind === 'triggers') {
      const row = { ...next[0], key: edit?.key ?? newSequence(triggers) }
      setTriggers(edit ? triggers.map((r) => (r.key === edit.key ? row : r)) : [...triggers, row])
      setWhen('device')
    } else if (pane.batch) {
      // Only fields the user actually changed need new card references.
      const before = pane.batch
      const merged = next.map((row) => {
        const previous = before.find((old) => old.step.field === row.step.field)
        if (!previous || row.source) return { ...row, key: sequence.current++ }
        if (previous.step.setting === row.step.setting) return previous
        return { ...row, index: previous.index, key: previous.key }
      })
      const result = rows.slice()
      result.splice(result.indexOf(before[0]), before.length, ...merged)
      setRows(result)
    } else if (edit) {
      const replacement = next[0]
      // A reused action points to its donor, not the edited row.
      const index = replacement.source ? replacement.index : edit.source ? undefined : edit.index
      setRows(
        rows.map((r) =>
          r.key === edit.key
            ? {
                ...replacement,
                index,
                key: edit.key,
                step: {
                  ...replacement.step,
                  ...(!replacement.source && !edit.source && { delay: edit.step.delay }),
                },
              }
            : r,
        ),
      )
    } else {
      setRows([...rows, ...next.map((row) => ({ ...row, key: sequence.current++ }))])
      requestAnimationFrame(() => {
        if (scroll.current) scroll.current.scrollTop = scroll.current.scrollHeight
      })
    }
    goto(undefined)
  }
  function move(i: number, delta: number) {
    const next = [...rows]
    next.splice(i + delta, 0, ...next.splice(i, 1))
    setRows(next)
  }
  function submit() {
    if (busy || !valid || pane.did) return
    save({
      op: creating ? 'create' : 'update',
      name: name.trim(),
      ...(scene && { id: scene.id, revision: scene.revision }),
      ...(creating && { enabled }),
      ...(timeChanged && { time }),
      ...(when === 'reuse' && donor && { triggerFrom: { id: donor.id, revision: donor.revision } }),
      ...(triggerChanged && { triggers: triggers.map((r) => r.choice ?? { index: r.index! }) }),
      ...(changed && { actions }),
    })
  }
  if (scene && (!scene.triggers.length || !scene.actions.length))
    return (
      <Sheet title={scene.name} description={details} close={close}>
        <div className="home-content">
          {summary(t('触发条件', 'Triggers'), scene.triggers, true)}
          {summary(t('满足以下条件时', 'Conditions'), scene.conditions, true)}
          {summary(t('执行动作', 'Actions'), scene.actions)}
          {summary(t('否则执行', 'Otherwise'), scene.otherwise)}
          <p className="subtle">
            {t(
              '米家只返回了部分内容，请在手机上编辑这条规则。',
              'Only partial details are available. Edit this rule in the Xiaomi Home app.',
            )}
          </p>
        </div>
      </Sheet>
    )
  const groups = groupSteps(rows)
  const devices = deviceCount(groups, t)
  const mainAction = t('添加执行动作', 'Add action')
  const triggerAction = t('添加触发条件', 'Add trigger')
  const locked = busy || !!pane.did
  const pickTrigger = () => goto({ kind: 'triggers' })
  const resetWhen = () => {
    setWhen('empty')
    setTriggers([])
    borrow(undefined)
    goto(undefined)
  }
  const dismiss = () => {
    if (!busy) close()
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v) dismiss()
      }}
    >
      <DialogContent
        className="scene-workbench"
        showCloseButton={false}
        data-picking={!!picker}
        onEscapeKeyDown={(e) => {
          if (picker || busy) {
            e.preventDefault()
            if (!busy) goto(undefined)
          }
        }}
      >
        <div className="scene-head">
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>
            <House size={14} />
            {details}
          </DialogDescription>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('关闭', 'Close')}
            disabled={busy}
            onClick={dismiss}
          >
            <X />
          </Button>
        </div>
        <div className="scene-columns">
          <div className="scene-flow" ref={scroll}>
            <fieldset disabled={locked}>
              <Input
                className="scene-name"
                aria-label={t('名称', 'Name')}
                value={name}
                maxLength={64}
                onChange={(e) => setName(e.target.value)}
                placeholder={t('给自动化起个名字', 'Name your automation')}
              />
              <AutomationStage
                kind="triggers"
                title={t('当以下情况发生', 'When this happens')}
                tools={
                  !scene &&
                  when !== 'empty' && (
                    <button onClick={resetWhen} className="stage-link">
                      {t('更换', 'Change')}
                    </button>
                  )
                }
              >
                {when === 'empty' && (
                  <div className="trigger-choices">
                    <button onClick={pickTrigger}>
                      <Fingerprint />
                      {t('设备状态', 'Device event')}
                    </button>
                    <button
                      onClick={() => {
                        setWhen('daily')
                        goto(undefined)
                      }}
                    >
                      <Clock3 />
                      {t('每天定时', 'Daily')}
                    </button>
                    <button
                      onClick={() => {
                        setWhen('manual')
                        goto(undefined)
                      }}
                    >
                      <MousePointerClick />
                      {t('手动执行', 'Tap to run')}
                    </button>
                    {!!automations.length && (
                      <button onClick={() => goto({ kind: 'reuse' })}>
                        <Copy />
                        {t('沿用条件', 'Reuse triggers')}
                      </button>
                    )}
                  </div>
                )}
                {when === 'daily' && (
                  <label className="time-row">
                    <Clock3 size={18} />
                    {t('每天执行时间', 'Daily time')}
                    <Input type="time" value={time} onChange={(e) => setTime(e.target.value)} />
                  </label>
                )}
                {when === 'manual' && (
                  <div className="time-row">
                    <MousePointerClick size={17} />
                    {t('手动执行', 'Run manually')}
                  </div>
                )}
                {when === 'reuse' && donor && summary(donor.name, donor.triggers, true)}
                {when === 'device' && (
                  <>
                    {triggers.map((r) => (
                      <div key={r.key} className="time-row">
                        {r.step.device ? (
                          <DeviceArt name={r.step.device} model={r.step.model} size={36} />
                        ) : (
                          <Zap size={16} />
                        )}
                        <span>{labels(r.step, items, t, true)}</span>
                        <Button
                          size="icon-sm"
                          variant="ghost"
                          aria-label={t('更换条件 ', 'Replace trigger ') + (triggers.indexOf(r) + 1)}
                          onClick={() => goto({ kind: 'triggers', edit: r })}
                        >
                          <Pencil />
                        </Button>
                        <Button
                          size="icon-sm"
                          variant="ghost"
                          aria-label={t('移除条件 ', 'Remove trigger ') + (triggers.indexOf(r) + 1)}
                          onClick={() => {
                            setTriggers(triggers.filter((x) => x !== r))
                            goto(undefined)
                          }}
                        >
                          <Trash2 />
                        </Button>
                      </div>
                    ))}
                    <button className="add-step" onClick={pickTrigger}>
                      <Plus size={15} />
                      {triggerAction}
                    </button>
                  </>
                )}
                {summary(t('满足以下条件时', 'Conditions'), scene?.conditions, true)}
              </AutomationStage>
              <AutomationStage
                kind="actions"
                title={t('就执行', 'Then do this')}
                tools={
                  rows.length > 0 && (
                    <small>
                      {devices && groups.length < rows.length && devices + ' · '}
                      {rows.length} {t('个动作', rows.length === 1 ? 'action' : 'actions')}
                    </small>
                  )
                }
              >
                <div className="step-list">
                  {groups.map((g) => (
                    <ActionGroup
                      key={g.rows[0].key}
                      {...g}
                      t={t}
                      items={items}
                      total={rows.length}
                      move={move}
                      goto={goto}
                      manuals={manuals}
                      remove={(r) => {
                        setRows(rows.filter((x) => x !== r))
                        goto(undefined)
                      }}
                      update={(r, patch) =>
                        setRows(rows.map((x) => (r === x ? { ...r, step: { ...r.step, ...patch } } : x)))
                      }
                    />
                  ))}
                </div>
                <div className="add-actions">
                  <button className="add-step" onClick={() => goto({ kind: 'actions' })}>
                    <Plus size={15} />
                    {mainAction}
                  </button>
                  <button
                    className="add-step"
                    onClick={() => apply([{ step: { label: '', title: '', text: '' } }])}
                  >
                    <Bell size={15} />
                    {t('添加手机通知', 'Add notification')}
                  </button>
                  {!!manuals.length && (
                    <button className="add-step" onClick={() => goto({ kind: 'scene' })}>
                      <CirclePlay size={15} />
                      {t('运行场景', 'Run a scene')}
                    </button>
                  )}
                </div>
                {summary(t('否则执行', 'Otherwise'), scene?.otherwise)}
                {((rows.length > 50 && changed) || (triggers.length > 50 && triggerChanged)) && (
                  <p role="alert" className="warning">
                    {t('触发条件和动作各最多 50 项。', 'Use up to 50 triggers and 50 actions.')}
                  </p>
                )}
              </AutomationStage>
            </fieldset>
          </div>
          <fieldset className="picker-frame" disabled={busy}>
            <ScenePicker
              key={pane.kind}
              t={t}
              items={items}
              catalog={catalog}
              reload={reload}
              pick={pane}
              goto={goto}
              scenes={pane.kind === 'reuse' ? automations : manuals}
              apply={apply}
              borrow={(s) => {
                borrow(s)
                setWhen('reuse')
                goto(undefined)
              }}
            />
          </fieldset>
        </div>
        <div className="scene-footer">
          {error && (
            <p className="warning" role="alert">
              {error}
            </p>
          )}
          {creating && when !== 'manual' && (
            <label>
              <Switch disabled={locked} checked={enabled} onCheckedChange={setEnabled} />
              {t('保存后启用', 'Enable after saving')}
            </label>
          )}
          <span className="spacer" />
          <Button variant="ghost" disabled={busy} onClick={dismiss}>
            {t('取消', 'Cancel')}
          </Button>
          <Button onClick={submit} disabled={locked || !valid}>
            {busy ? t('正在保存…', 'Saving…') : t('保存到米家', 'Save to Xiaomi Home')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}

function ActionGroup({
  t,
  items,
  start,
  rows,
  did,
  total,
  move,
  remove,
  update,
  goto,
  manuals,
}: {
  t: Text
  items: SceneIndex
  start: number
  rows: StepRow[]
  did: string
  total: number
  manuals: MobileScene[]
  move: (i: number, delta: number) => void
  remove: (r: StepRow) => void
  update: (r: StepRow, patch: Partial<MobileStep>) => void
  goto: (next: Pick) => void
}) {
  const first = rows[0].step
  const [expanded, toggle] = useState(false)
  const device = items.get(did)
  const group = rows.length > 1
  const batch =
    group &&
    device &&
    new Set(rows.map((r) => r.step.field)).size === rows.length &&
    rows.every(
      (r) =>
        !r.source &&
        r.step.field?.startsWith('p.') &&
        r.step.setting != null &&
        matchCard(
          r.step,
          device.actions.filter((c) => !c.reuse),
        ),
    )
  const headline =
    device?.name ??
    first.device ??
    (first.title != null
      ? t('手机通知', 'Phone notification')
      : first.target
        ? t('运行手动场景', 'Run a scene')
        : stepLabel(first, items, t))
  return (
    <div className="step-card">
      {group && (
        <div className="group-header">
          <button className="step-summary" aria-expanded={expanded} onClick={() => toggle(!expanded)}>
            <DeviceArt name={headline} model={device?.model} size={43} />
            <span>
              <b>{headline}</b>
              <small>{rows.map((r) => stepLabel(r.step, items, t)).join(' · ')}</small>
            </span>
            <ChevronDown className={expanded ? 'rotate-180' : ''} size={17} />
          </button>
          {batch && (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={t('编辑设备动作 ', 'Edit device actions ') + headline}
              onClick={() => goto({ kind: 'actions', did, batch: rows })}
            >
              <Pencil />
            </Button>
          )}
        </div>
      )}
      {(!group || expanded) &&
        rows.map((r, j) => {
          const { step } = r
          const i = start + j,
            number = ' ' + (i + 1)
          const notice = step.text != null
          const scene = step.target != null
          const editable = device?.actions.some((c) => !c.reuse)
          const targetName = manuals.find((s) => s.id === step.target)?.name ?? step.label
          const content = scene ? targetName : stepLabel(step, items, t)
          const canEdit = editable || (scene && manuals.length > 0)
          const edit = () =>
            goto({ kind: scene ? 'scene' : 'actions', did: scene ? undefined : deviceKey(step), edit: r })
          return (
            <div className="step-item" key={r.key}>
              <div className="step-detail">
                {!group &&
                  (did ? (
                    <DeviceArt name={headline} model={device?.model} size={43} />
                  ) : notice ? (
                    <Bell size={18} />
                  ) : scene ? (
                    <CirclePlay size={18} />
                  ) : null)}
                <div className="step-caption">
                  {!group && <b>{headline}</b>}
                  {(did || scene) &&
                    (canEdit ? (
                      <button
                        className="edit-choice"
                        onClick={edit}
                        aria-label={t('编辑动作', 'Edit action') + number}
                      >
                        {content}
                        <Pencil size={13} />
                      </button>
                    ) : (
                      <small>{content}</small>
                    ))}
                  {!!step.delay && <small>{t('延时 ', 'Delay ') + step.delay + 's'}</small>}
                </div>
                {!editable && typeof step.value === 'boolean' && (
                  <Switch
                    aria-label={t('开关', 'Power') + number}
                    checked={step.value}
                    onCheckedChange={(value) => update(r, { value, setting: value })}
                  />
                )}
                <div className="step-tools">
                  {total > 1 && (
                    <>
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        aria-label={t('上移', 'Move up') + number}
                        disabled={i === 0}
                        onClick={() => move(i, -1)}
                      >
                        <ArrowUp />
                      </Button>
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        aria-label={t('下移', 'Move down') + number}
                        disabled={i === total - 1}
                        onClick={() => move(i, 1)}
                      >
                        <ArrowDown />
                      </Button>
                    </>
                  )}
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    aria-label={t('移除动作', 'Remove action') + number}
                    onClick={() => remove(r)}
                  >
                    <Trash2 />
                  </Button>
                </div>
              </div>
              {notice && (
                <div className="notice-fields">
                  <Input
                    aria-label={t('通知标题', 'Title') + number}
                    placeholder={t('通知标题', 'Title')}
                    maxLength={64}
                    value={step.title ?? ''}
                    onChange={(e) => update(r, { title: e.target.value })}
                  />
                  <Input
                    aria-label={t('通知内容', 'Message') + number}
                    placeholder={t('通知内容', 'Message')}
                    maxLength={256}
                    value={step.text ?? ''}
                    onChange={(e) => update(r, { text: e.target.value })}
                  />
                </div>
              )}
            </div>
          )
        })}
    </div>
  )
}
