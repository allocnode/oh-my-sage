import { useEffect, useMemo, useState, useEffectEvent } from 'react'
import {
  deviceIds,
  emptySnapshot,
  inputsFor,
  isHubRule,
  sampledScenario,
  sampleRule,
  type Snapshot,
} from './rehearsal'
import type { Draft, Comparison } from './model'
import { native } from './native'

export function useRehearsal(d: Draft, connection?: string) {
  const inputs = useMemo(() => inputsFor(d.before, d.after), [d.before, d.after])
  const ids = useMemo(() => deviceIds(d.before, d.after), [d.before, d.after])
  const [manual, request] = useState<{ graph: Draft['before']; rev: number }>()
  const rev = manual?.graph === d.before ? manual.rev : 0
  const enabled = !!connection && !d.example && (isHubRule(d) || rev > 0)
  // A time or target value adjustment doesn't change which devices a rule depends on.
  const signature = JSON.stringify([ids, Array.from(inputs.values(), (i) => [i.key, i.read])])
  const key = useMemo(
    () => ({ enabled, signature, rev, connection, graph: d.before }),
    [enabled, signature, rev, connection, d.before],
  )
  const [observed, store] = useState<{ key: typeof key; data: Snapshot; done: boolean }>()
  const empty = useMemo(emptySnapshot, [])
  // Keep the names and choices for a retry, even if the hub just went offline.
  const previous =
    observed?.key.graph === d.before &&
    observed.key.connection === connection &&
    observed.key.signature === signature
      ? observed.data
      : undefined
  const snapshot = useMemo(
    () =>
      observed?.key === key
        ? observed.data
        : previous
          ? { ...empty, meta: previous.meta, devices: previous.devices }
          : empty,
    [observed, key, previous, empty],
  )
  const loading = enabled && (observed?.key !== key || !observed.done)
  const collect = useEffectEvent((alive: () => boolean, notify: (snap: Snapshot) => void) =>
    sampleRule(inputs, ids, alive, native.read, notify, previous),
  )
  useEffect(() => {
    if (!key.enabled) return
    let active = true
    const read = setTimeout(() => {
      const send = (data: Snapshot, done: boolean) => {
        if (active) store({ key, data, done })
      }
      void collect(
        () => active,
        (data) => send(data, false),
      ).then(
        (data) => send(data, true),
        () => send(empty, true),
      )
    }, 0)
    return () => {
      active = false
      clearTimeout(read)
    }
  }, [key, empty])
  const scenario = useMemo(
    () => sampledScenario(d.scenario, inputs, snapshot),
    [d.scenario, inputs, snapshot],
  )
  const view = useMemo(() => ({ ...d, scenario }), [d, scenario])
  const [attempt, run] = useState(0)
  const [response, set] = useState<{ draft: Draft; attempt: number; result?: Comparison; error?: string }>()
  useEffect(() => {
    if (loading) return
    let active = true
    const timer = setTimeout(() => {
      void native.compare(view).then(
        (result) => {
          if (active) set({ draft: view, attempt, result })
        },
        (e) => {
          if (active) set({ draft: view, attempt, error: e instanceof Error ? e.message : String(e) })
        },
      )
    }, 180)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [view, attempt, loading])
  const shown = response?.draft === view && response.attempt === attempt ? response : undefined
  return {
    snapshot,
    inputs,
    loading,
    view,
    result: shown?.result,
    error: shown?.error,
    run: () => run((x) => x + 1),
    reload: () => request({ graph: d.before, rev: rev + 1 }),
  }
}
