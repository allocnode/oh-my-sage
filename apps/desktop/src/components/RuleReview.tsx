import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Sheet } from './Fields'
import { Button } from './ui/button'
import type { Rule, Text } from '@/lib/model'
import './rule-review.css'

type Version = {
  key: string
  time: number
  name: string
  enabled: boolean
  added: number
  removed: number
  changed: number
  layout: boolean
  identical: boolean
}
type HistoryResult = { base: unknown; versions: Version[] }
type Finding = {
  type: string
  severity: string
  rules?: string[]
  ruleIds?: string[]
  rule?: string
  ruleId?: string
  writers?: { rule: string; ruleId: string; constant?: number | boolean | null }[]
}
type Scan = {
  dependencies?: { fromRuleId: string; fromRule: string; toRuleId: string; toRule: string }[]
  enabled: number
  incomplete: boolean | number
  alerts: Finding[]
}

function describe(t: Text, kind: string) {
  const messages: Record<string, string> = {
    different_values: t(
      '同一个设置有不同的指令，后执行的可能覆盖前一条。',
      'Different commands may override each other.',
    ),
    shared_target: t(
      '多条自动化修改同一个设置。看看是否需要重复执行。',
      'Several rules change the same setting. Check for duplicate actions.',
    ),
    potential_feedback: t(
      '这些动作可能反过来触发原来的规则，造成循环。',
      'These actions may trigger the original rule again.',
    ),
    same_revision: t('规则内容相同，可能会执行两次。', 'Identical rules may run twice.'),
    same_clock: t(
      '定时条件相同。检查同时执行的动作是否相容。',
      'These rules share a schedule. Check that the actions work together.',
    ),
    inverted_range: t(
      '条件的下限比上限大，请调换两个数值。',
      'The lower limit exceeds the upper limit. Swap the values.',
    ),
    unreachable: t(
      '有卡片没有接到触发条件，请检查连线。',
      'A card has no path from a trigger. Check the wiring.',
    ),
  }
  return messages[kind] ?? t('检查相关规则的条件和动作。', 'Check the related triggers and actions.')
}

function Findings({ t, data, find }: { t: Text; data: Scan; find: (id: string) => void }) {
  return (
    <>
      <p className="subtle">
        {t('已检查 ' + data.enabled + ' 条启用的自动化', 'Checked ' + data.enabled + ' enabled rules')}
      </p>
      {!!data.incomplete && (
        <p className="warning" role="alert">
          {t(
            '部分规则没能完整检查，下方只显示已检查的结果。',
            'Some checks were incomplete. Only available results are shown.',
          )}
        </p>
      )}
      {!data.alerts.length && (
        <p>{t('已检查的规则中没有发现明显冲突。', 'No obvious conflicts in the rules checked.')}</p>
      )}
      {data.alerts.map((alert, i) => {
        const rows = alert.writers?.length
          ? alert.writers
          : (alert.rules?.length ? alert.rules : [alert.rule]).map((rule, j) => ({
              rule,
              ruleId: alert.ruleIds?.[j] ?? alert.ruleId,
              constant: null,
            }))
        return (
          <article key={i} className="rule-review-item" data-severity={alert.severity}>
            <strong>{describe(t, alert.type)}</strong>
            <div className="rule-links">
              {rows.map(
                ({ rule, ruleId, constant }, j) =>
                  rule && (
                    <button key={j} disabled={!ruleId} onClick={() => ruleId && find(ruleId)}>
                      {rule}
                      {constant != null
                        ? ' · ' +
                          (typeof constant === 'boolean'
                            ? constant
                              ? t('开启', 'On')
                              : t('关闭', 'Off')
                            : constant)
                        : ''}
                    </button>
                  ),
              )}
            </div>
          </article>
        )
      })}
      {!!data.dependencies?.length && (
        <details className="rule-review-item">
          <summary>
            {t('哪些规则会互相触发', 'Linked rules')} · {data.dependencies.length}
          </summary>
          <p className="subtle">
            {t('前一条规则的动作可能触发后一条。', 'The first rule may trigger the next one.')}
          </p>
          {data.dependencies.map((row, i) => (
            <div key={i} className="rule-links">
              <button onClick={() => find(row.fromRuleId)}>{row.fromRule}</button>→
              <button onClick={() => find(row.toRuleId)}>{row.toRule}</button>
            </div>
          ))}
        </details>
      )}
    </>
  )
}
function delta(v: Version, rule: Rule, t: Text) {
  if (v.identical) return t('与当前版本相同', 'Same as current')
  return (
    [
      v.added && t('增加 ' + v.added + ' 张卡片', 'Add ' + v.added + ' cards'),
      v.removed && t('移除 ' + v.removed + ' 张卡片', 'Remove ' + v.removed + ' cards'),
      v.changed && t('修改 ' + v.changed + ' 张卡片', 'Change ' + v.changed + ' cards'),
      v.layout && t('调整布局', 'Adjust layout'),
      v.name !== rule.name && t('更改名称', 'Rename'),
      v.enabled !== rule.enable && (v.enabled ? t('启用规则', 'Enable rule') : t('停用规则', 'Disable rule')),
    ]
      .filter(Boolean)
      .join(' · ') || t('恢复规则配置', 'Restore settings')
  )
}

type Props = {
  target: Rule | 'conflicts'
  t: Text
  studio: boolean
  close: () => void
  restored: () => void
  find: (id: string) => void
}
export function RuleReview({ target, t, studio, close, restored, find }: Props) {
  const [data, show] = useState<HistoryResult | Scan>()
  const [error, fail] = useState('')
  const [refresh, retry] = useState(0)
  const [selected, select] = useState<Version>()
  const [saving, save] = useState(false)
  const conflicts = target === 'conflicts'
  useEffect(() => {
    let active = true
    const request = conflicts
      ? invoke<Scan>('rule_conflicts')
      : invoke<HistoryResult>('rule_versions', { id: target.id })
    request
      .then((value) => {
        if (active) show(value)
      })
      .catch(() => {
        if (active)
          fail(t('无法读取规则，请检查家庭服务连接。', 'Could not load rules. Check your home service.'))
      })
    return () => {
      active = false
    }
  }, [target, refresh])
  async function restore() {
    if (conflicts || !data || !('versions' in data) || !selected || saving) return
    save(true)
    try {
      await invoke('restore_rule', { id: target.id, key: selected.key, base: data.base })
      restored()
    } catch (e) {
      fail(
        e === 'editor_conflict'
          ? t('规则已有新改动，请刷新后重新对比。', 'This rule has changed. Refresh to compare again.')
          : t(
              '没能确认恢复结果。请先刷新，查看中枢上的最新版本。',
              'Restore could not be verified. Refresh to check the current version.',
            ),
      )
      show(undefined)
      select(undefined)
    } finally {
      save(false)
    }
  }
  return (
    <Sheet
      title={conflicts ? t('检查冲突', 'Check conflicts') : t('历史版本', 'Version history')}
      description={
        conflicts
          ? t(
              '只分析已启用的自动化，不会操作设备。点击规则名称可在清单中找到它。',
              'Checks enabled rules without controlling devices. Select a name to find it in the list.',
            )
          : target.name
      }
      close={() => {
        if (!saving) close()
      }}
    >
      <div className="rule-review">
        {error ? (
          <>
            <p role="alert" className="warning">
              {error}
            </p>
            <Button
              onClick={() => {
                fail('')
                retry((n) => n + 1)
              }}
            >
              {t('刷新', 'Refresh')}
            </Button>
          </>
        ) : !data ? (
          <p role="status">{t('正在读取规则…', 'Reading rules…')}</p>
        ) : 'alerts' in data ? (
          <Findings data={data} t={t} find={find} />
        ) : !conflicts && !data.versions.length ? (
          <p>
            {t(
              '这台电脑上还没有旧版本。下次用桌面编辑器保存改动时，原版本会留在这里。',
              'No previous versions on this computer. Your next desktop edit will save the previous version here.',
            )}
          </p>
        ) : (
          !conflicts && (
            <>
              <p className="subtle">{t('恢复后会有这些变化', 'Changes if restored')}</p>
              {(selected ? [selected] : data.versions).map((v) => (
                <article key={v.key} className="rule-review-item">
                  <div className="rule-links">
                    <strong>{new Date(v.time).toLocaleString(t('zh-CN', 'en'))}</strong>
                    <span>{v.enabled ? t('启用', 'Enabled') : t('停用', 'Disabled')}</span>
                  </div>
                  {v.name !== target.name && <p>{v.name}</p>}
                  <p className="subtle">{delta(v, target, t)}</p>
                  {!v.identical && !selected && (
                    <Button size="sm" variant="outline" onClick={() => select(v)}>
                      {t('恢复此版本', 'Restore this version')}
                    </Button>
                  )}
                </article>
              ))}
              {selected && (
                <>
                  <p>
                    {t('确认将这个版本写回米家中枢？', 'Restore this version on your hub?')}
                    {studio &&
                      t(
                        ' 极客版画布会重新加载，未保存的编辑会丢失。',
                        ' The canvas will reload and discard unsaved edits.',
                      )}
                  </p>
                  <div className="end">
                    <Button variant="outline" disabled={saving} onClick={() => select(undefined)}>
                      {t('返回', 'Back')}
                    </Button>
                    <Button disabled={saving} onClick={restore}>
                      {saving ? t('正在恢复…', 'Restoring…') : t('确认恢复', 'Confirm restore')}
                    </Button>
                  </div>
                </>
              )}
            </>
          )
        )}
      </div>
    </Sheet>
  )
}
