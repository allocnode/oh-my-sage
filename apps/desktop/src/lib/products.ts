import { useEffect, useSyncExternalStore } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import type { Text } from './model'
import { native } from './native'

type Labels = { en: string; zh_cn: string }
export type ProductInfo = {
  name?: string | null
  brand?: string | null
  group?: string | null
  productId?: number | null
  subcategoryId?: number | null
  manufacturer?: string | null
  type?: string | null
  typeNames?: Labels | null
  icon?: string | null
  fallbackIcon?: string | null
}
export type ProductResult = {
  profiles: Record<string, ProductInfo>
  stale: boolean
  types?: Record<string, Labels>
  typeRevision?: number
}
let typeNames = new Map<string, Labels>()
let typeRevision = 0

const validModel = (key: string) => key.length <= 96 && /^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)+$/.test(key)
const portrait = /^\.\/product\/[0-9a-f]{64}$/
export function validPortrait(path: string, model: string) {
  return portrait.test(path) || (validModel(model) && path === './catalog/' + model)
}
export function localPhoto(path?: string | null) {
  return path && portrait.test(path) ? new URL(path, convertFileSrc('index.html', 'sage-geek')).href : null
}

export function deviceType(urn?: string, p?: ProductInfo) {
  // In a V3 description the fourth field says "device". The modules
  // describe separate functions, none of which alone identifies the product.
  if (urn?.startsWith('urn:aiot-spec-v3:')) return ''
  return urn?.match(/^urn:miot-spec-v2:device:([^:]+):/)?.[1] ?? p?.type ?? ''
}

// Public product information can be shared across homes. Device identity,
// room membership, present state and card availability stay on each DID.
let book = new Map<string, ProductInfo>()
const listeners = new Set<() => void>()
const due = new Map<string, number>()
const pending = new Set<string>()
const active = new Map<string, number>()
let timer = false
let check: number | undefined
const checkInterval = 30 * 60_000
function refreshVisible() {
  if (!document.hidden) requestProducts(active.keys())
}

function subscribe(listener: () => void) {
  if (!listeners.size) {
    // Share one local freshness check across all tiles in a long-lived
    // window. Only the native index decides which remote tables are due.
    window.addEventListener('focus', refreshVisible)
    document.addEventListener('visibilitychange', refreshVisible)
    check = window.setInterval(refreshVisible, checkInterval)
  }
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
    if (!listeners.size) {
      window.removeEventListener('focus', refreshVisible)
      document.removeEventListener('visibilitychange', refreshVisible)
      window.clearInterval(check)
    }
  }
}

function merge(
  models: string[],
  { profiles, types, typeRevision: revision }: ProductResult,
  atRequest = book,
) {
  let next: Map<string, ProductInfo> | undefined
  if (types && revision && revision > typeRevision) {
    typeNames = new Map(Object.entries(types))
    typeRevision = revision
    next = new Map(book)
  }
  for (const key of models) {
    const value = profiles[key]
    if (!value || typeof value !== 'object') continue
    const row = { ...value, icon: localPhoto(value.icon), fallbackIcon: localPhoto(value.fallbackIcon) }
    // A phone photo may have arrived while reading an older on-disk index.
    const current = book.get(key)
    if (current && current !== atRequest.get(key) && current.icon) {
      row.name = current.name || row.name
      if (row.icon !== current.icon) row.fallbackIcon = row.icon ?? current.fallbackIcon ?? null
      row.icon = current.icon
    }
    next ??= new Map(book)
    next.set(key, row)
  }
  if (!next) return
  book = next
  for (const f of listeners) f()
}

export function includeMobileProducts(profiles: ProductResult['profiles'] | undefined) {
  if (profiles) merge(Object.keys(profiles).filter(validModel), { profiles, stale: false })
}

async function load(models: string[]) {
  let retry = 60_000
  try {
    for (const refresh of [false, true]) {
      const atRequest = book
      const rows = await native.productProfiles(models, refresh)
      if (!rows) return
      merge(models, rows, atRequest)
      if (!rows.stale) {
        retry = checkInterval
        break
      }
    }
  } catch {
    // The existing profile and the hub's own pictures remain usable offline.
  } finally {
    for (const key of models) due.set(key, Date.now() + retry)
  }
}

export function requestProducts(models: Iterable<string>) {
  for (const key of models) {
    if (!validModel(key) || (due.get(key) ?? 0) > Date.now()) continue
    due.set(key, Infinity)
    pending.add(key)
  }
  if (timer || !pending.size) return
  timer = true
  queueMicrotask(() => {
    timer = false
    const keys = [...pending]
    pending.clear()
    for (let i = 0; i < keys.length; i += 1024) void load(keys.slice(i, i + 1024))
  })
}

function useProductRequests(keys: string) {
  useEffect(() => {
    if (!keys) return
    const models = keys.split(' ')
    for (const key of models) active.set(key, (active.get(key) ?? 0) + 1)
    requestProducts(models)
    return () => {
      for (const key of models) {
        const count = (active.get(key) ?? 1) - 1
        if (count) active.set(key, count)
        else active.delete(key)
      }
    }
  }, [keys])
}

export function useProducts(models: string[]) {
  useProductRequests([...new Set(models.filter(validModel))].join(' '))
  return useSyncExternalStore(subscribe, () => book)
}

export function useProduct(model: string) {
  useProductRequests(validModel(model) ? model : '')
  return useSyncExternalStore(subscribe, () => book.get(model))
}

export function productTypes(p: ProductInfo | undefined, urn?: string) {
  const code = deviceType(urn, p)
  return typeNames.get(code) ?? (code && code === p?.type ? p?.typeNames : undefined)
}

export function productCategory(p: ProductInfo | undefined, t: Text, urn?: string) {
  const labels = productTypes(p, urn)
  return labels ? t(labels.zh_cn, labels.en) : p?.group || ''
}
export function editorCategory(model: string, urn: string) {
  return productCategory(book.get(model), (zh) => zh, urn)
}

export function productLabel(p: ProductInfo | undefined, t: Text, urn?: string) {
  return [
    ...new Set([p?.name, productCategory(p, t, urn), p?.brand || p?.manufacturer].filter(Boolean)),
  ].join(' · ')
}
