import { invoke, isTauri } from '@tauri-apps/api/core'
import type {
  Agents,
  Comparison,
  Device,
  Draft,
  Graph,
  Rule,
  Service,
  Login,
  Plan,
  Target,
  Probe,
} from './model'

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) return Promise.reject(Error('desktop_only'))
  return invoke<T>(command, args)
}
export interface ConfiguredService {
  endpoint: string
  source: string
  canConnect: boolean
}
interface Discovery {
  services: string[]
  hosts: string[]
  configured?: ConfiguredService[]
}
export const native = {
  features: () => call<string[]>('home_tools'),
  read: (name: string, args: Record<string, unknown> = {}) =>
    call<Record<string, unknown>>('home_read', { name: 'mijia_' + name, args }),
  preview: (name: string, args: Record<string, unknown>) =>
    call<{ token: string; report: Record<string, unknown> }>('home_preview', { name: 'mijia_' + name, args }),
  confirm: (token: string) => call<Record<string, unknown>>('home_confirm', { token }),
  discover: () => call<Discovery>('discover_services'),
  connectConfigured: (endpoint: string, source: string) =>
    call<Service>('connect_configured', { endpoint, source }),
  models: () => call<string[]>('agent_models', { agent: 'opencode' }),
  setupLocal: () => call<Service>('start_managed'),
  reopen: () => call<Service>('reopen_service'),
  startup: (enabled?: boolean) => call<boolean>('manage_startup', { enabled }),
  remember: () => call<void>('remember_service'),
  forget: () => call<void>('forget_service'),
  restore: () => call<Service>('restore_service'),
  pair: (endpoint: string, code: string, password?: string) =>
    call<Service>('pair_service', { endpoint, code, password }),
  login: (op: string, attempt?: string, did?: string) => call<Login>('account_step', { op, attempt, did }),
  xiaomi: (link: string) => call<void>('open_xiaomi', { link }),
  fingerprint: (host: string, port: number) =>
    call<{ fingerprint: string; algorithm: string }>('nas_fingerprint', { host, port }),
  probe: (target: Target) => call<Probe>('nas_probe', { target }),
  install: (target: Target) => call<Plan>('nas_install', { target }),
  manual: (host: string, port: number) => call<Plan>('nas_manual', { host, port }),
  compose: (content: string) => call<boolean>('export_compose', { content }),
  save: (content: string) => call<boolean>('export_draft', { content }),
  status: () => call<Service>('service_status'),
  start: () => call<Service>('start_local'),
  connect: (endpoint: string, token: string) =>
    call<Service>('connect_with_password', { endpoint, token: token || undefined }),
  disconnect: () => call<Service>('disconnect_service'),
  rules: () => call<{ graphs: Rule[] }>('list_graphs'),
  graph: (id: string) => call<{ graph: Graph }>('get_graph', { id }),
  devices: () => call<{ devices: Device[] }>('list_devices'),
  device: (did: string) => call<unknown>('get_device', { did }),
  agents: () => call<Agents>('detect_agents'),
  compare: ({ before, after, scenario }: Draft) =>
    call<Comparison>('compare_rules', { before, after, scenario }),
}
