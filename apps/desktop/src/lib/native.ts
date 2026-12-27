import { invoke, isTauri } from '@tauri-apps/api/core'
import type { Agents, Comparison, Device, Draft, Graph, Rule, Service } from './model'

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) return Promise.reject(Error('desktop_only'))
  return invoke<T>(command, args)
}
export const native = {
  save: (content: string) => call<boolean>('export_draft', { content }),
  status: () => call<Service>('service_status'),
  start: () => call<Service>('start_local'),
  connect: (endpoint: string, token: string) =>
    call<Service>('connect_shared', { endpoint, token: token || undefined }),
  disconnect: () => call<Service>('disconnect_service'),
  rules: () => call<{ graphs: Rule[] }>('list_graphs'),
  graph: (id: string) => call<{ graph: Graph }>('get_graph', { id }),
  devices: () => call<{ devices: Device[] }>('list_devices'),
  device: (did: string) => call<unknown>('get_device', { did }),
  agents: () => call<Agents>('detect_agents'),
  compare: ({ before, after, scenario }: Draft) =>
    call<Comparison>('compare_rules', { before, after, scenario }),
}
