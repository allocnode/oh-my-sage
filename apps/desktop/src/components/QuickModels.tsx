import { useEffect, useRef, useState } from 'react'
import { Popover } from 'radix-ui'
import { Check, ChevronDown, Settings2, RotateCcw } from 'lucide-react'
import { isTauri } from '@tauri-apps/api/core'
import { native } from '@/lib/native'
import { localAgents, type LocalAgent, type ModelInfo } from '@/lib/agent'
import { AgentIcon, agentName, initialModel, ModelList, names } from './AgentChooser'
import type { Text } from '@/lib/model'
import type { Model, Thread } from './Chat'
import './quick.css'

import { UsageMeters } from './UsageMeters'
export function QuickModels({
  config,
  t,
  edit,
  change,
  disabled,
  thread,
  ask,
}: {
  config: Model
  t: Text
  edit: () => void
  change: (v: Model) => void
  disabled: boolean
  thread: Thread
  ask: string
}) {
  const [menu, open] = useState('')
  const [available, set] = useState<LocalAgent[]>([])

  const [catalog, update] = useState<{ agent: LocalAgent; models: ModelInfo[] }>()
  const saved = useRef(new Map<string, Model>())
  const { agent, model } = config
  useEffect(() => {
    if (!isTauri() || menu !== 'provider') return
    let live = true
    native
      .agents()
      .then(({ agents }) => {
        if (live) set(localAgents.filter((id) => agents.some((a) => a.callable && a.id === id)))
      })
      .catch(() => {})
    return () => {
      live = false
    }
  }, [menu])
  useEffect(() => {
    update(undefined)
    if (!agent || !isTauri()) return
    let live = true
    native
      .models(agent)
      .then((ms) => {
        if (live) update({ agent, models: ms })
      })
      .catch(() => {})
    return () => {
      live = false
    }
  }, [agent, model])
  const models = agent && catalog?.agent === agent ? catalog.models : []
  const current =
    models.find((m) => m.id === model) ?? (config.selected?.id === model ? config.selected : undefined)
  const levels = current?.efforts ?? []
  const effort = config.options?.effort ?? current?.defaultEffort ?? ''
  const label = (v: string) => t(Object.hasOwn(names, v) ? names[v] : v, v)
  const select = (v: Model) => {
    saved.current.set(agent ?? 'api', config)
    change(v)
    open('')
  }
  const setEffort = (v?: string) =>
    change({ ...config, selected: current, options: { ...config.options, effort: v } })
  return (
    <div className="quick-tools">
      <UsageMeters
        key={JSON.stringify([agent || config.baseURL, model])}
        {...{ config, thread, t, current, ask, models }}
      />
      <Popover.Root open={menu === 'provider'} onOpenChange={(v) => open(v ? 'provider' : '')}>
        <Popover.Trigger className="quick-pill" disabled={disabled}>
          <span>{agent ? agentName(agent) : model ? 'API' : t('助手', 'Provider')}</span>
          <ChevronDown size={13} />
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content
            className="quick-pop quick-agents"
            side="top"
            sideOffset={10}
            collisionPadding={12}
          >
            {available.map((id) => (
              <button
                key={id}
                onClick={() => (id === agent ? open('') : select(saved.current.get(id) ?? initialModel(id)))}
              >
                <AgentIcon id={id} />
                {agentName(id)}
                {id === agent && <Check size={15} />}
              </button>
            ))}
            {agent && saved.current.has('api') && (
              <button onClick={() => select(saved.current.get('api')!)}>API</button>
            )}
            <button
              onClick={() => {
                open('')
                edit()
              }}
            >
              <Settings2 size={16} />
              {t('助手与 API 设置', 'Assistant & API settings')}
            </button>
          </Popover.Content>
        </Popover.Portal>
      </Popover.Root>
      <Popover.Root
        open={menu === 'model'}
        onOpenChange={(v) => {
          if (!agent && (!model || !isTauri())) {
            edit()
            return
          }
          open(v ? 'model' : '')
        }}
      >
        <Popover.Trigger className="quick-pill quick-active" disabled={disabled}>
          <span>
            {current?.name ||
              model ||
              (agent ? t('默认模型', 'Default model') : t('设置模型', 'Set up model'))}
          </span>
          {levels.length > 0 && <b>{label(effort) || t('默认', 'Default')}</b>}
          <ChevronDown size={13} />
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content
            className="quick-pop quick-models"
            side="top"
            align="end"
            sideOffset={10}
            collisionPadding={12}
          >
            {levels.length > 0 && (
              <div className="quick-level">
                <div>
                  {t('思考强度', 'Reasoning')}
                  <strong>{label(effort) || t('默认', 'Default')}</strong>
                  <button title={t('恢复默认', 'Restore default')} onClick={() => setEffort()}>
                    <RotateCcw size={15} />
                  </button>
                </div>
                {levels.length > 1 && levels.includes(effort) && (
                  <input
                    className="quick-range"
                    type="range"
                    min={0}
                    max={levels.length - 1}
                    value={levels.indexOf(effort)}
                    aria-label={t('思考强度', 'Reasoning effort')}
                    aria-valuetext={label(effort)}
                    style={{
                      background:
                        'linear-gradient(to right, #1677e9 ' +
                        (100 * levels.indexOf(effort)) / (levels.length - 1) +
                        '%, var(--line) 0)',
                    }}
                    onChange={(e) => setEffort(levels[e.target.valueAsNumber])}
                  />
                )}
                <div className="quick-track">
                  {levels.map((v) => (
                    <button key={v} aria-pressed={v === effort} onClick={() => setEffort(v)}>
                      {label(v)}
                    </button>
                  ))}
                </div>
              </div>
            )}
            <ModelList compact config={config} t={t} change={select} />
          </Popover.Content>
        </Popover.Portal>
      </Popover.Root>
    </div>
  )
}
