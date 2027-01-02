import type { LocalAgent, ModelInfo } from './agent'
import { Channel, invoke, isTauri } from '@tauri-apps/api/core'
import type { ProductResult } from './products'
import type { Catalog, MobileInput, MobileList, MobileReply } from './mobileScenes'
import type {
  Agents,
  Comparison,
  Device,
  Draft,
  Graph,
  Rule,
  Service,
  WorkerReport,
  Login,
  Plan,
  Target,
  Probe,
} from './model'

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) return Promise.reject(Error('desktop_only'))
  return invoke<T>(command, args)
}
const catalogs = new Map<LocalAgent, Promise<ModelInfo[]>>()
function models(agent: LocalAgent, refresh = false) {
  const loading = catalogs.get(agent)
  if (loading && !refresh) return loading
  const task = call<ModelInfo[]>('agent_models', { agent, refresh }).finally(() => {
    if (catalogs.get(agent) === task) catalogs.delete(agent)
  })
  catalogs.set(agent, task)
  return task
}
export interface ConfiguredService {
  endpoint: string
  source: string
  canConnect: boolean
}
export type UpdateInfo = {
  version: string
  available: boolean
  canInstall: boolean
  staged: boolean
}
interface Discovery {
  services: string[]
  hosts: string[]
  configured?: ConfiguredService[]
}
export const native = {
  productProfiles: (models: string[], refresh: boolean) =>
    call<ProductResult>('product_profiles', { models, refresh }),
  watchWorker: (receive: (event: WorkerReport) => void) => {
    if (!isTauri()) return
    const channel = new Channel<WorkerReport>()
    channel.onmessage = receive
    void call<void>('watch_worker', { channel }).catch(() => {})
    return () => {
      channel.onmessage = () => {}
    }
  },
  restart: () => call<Service>('restart_worker'),
  validateModel: (baseUrl: string, model: string, apiKey: string) =>
    call<void>('validate_model', { baseUrl, model, apiKey }),
  features: () => call<string[]>('home_tools'),
  read: (name: string, args: Record<string, unknown> = {}) =>
    call<Record<string, unknown>>('home_read', { name: 'mijia_' + name, args }),
  preview: (name: string, args: Record<string, unknown>) =>
    call<{ token: string; report: Record<string, unknown> }>('home_preview', { name: 'mijia_' + name, args }),
  confirm: (token: string) => call<Record<string, unknown>>('home_confirm', { token }),
  discover: () => call<Discovery>('discover_services'),
  connectConfigured: (endpoint: string, source: string) =>
    call<Service>('connect_configured', { endpoint, source }),
  models,
  apiModels: (baseUrl: string, apiKey: string) =>
    call<Array<string | ModelInfo>>('api_models', { baseUrl, apiKey }),
  setupLocal: () => call<Service>('start_managed'),
  loginDiagnostics: () => call<string>('login_diagnostics'),
  reopen: () => call<Service>('reopen_service'),
  startup: (enabled?: boolean) => call<boolean>('manage_startup', { enabled }),
  silentStart: (enabled?: boolean) => call<boolean>('manage_silent_start', { enabled }),
  updateSupported: () => call<boolean>('update_supported'),
  checkUpdate: () => call<UpdateInfo>('check_update'),
  installUpdate: (version: string, restart: boolean) => call<void>('install_update', { version, restart }),
  cancelUpdate: () => call<void>('cancel_update'),
  openReleases: () => call<void>('open_releases'),
  remember: () => call<void>('remember_service'),
  forget: () => call<void>('forget_service'),
  restore: () => call<Service>('restore_service'),
  pair: (endpoint: string, code: string, password?: string) =>
    call<Service>('pair_service', { endpoint, code, password }),
  login: (op: string, attempt?: string, did?: string) => call<Login>('account_step', { op, attempt, did }),
  mobileScenes: (input: MobileInput) => call<MobileReply>('mobile_scenes', { input }),
  mobileCatalog: ({ home, scope, source }: Pick<MobileList, 'home' | 'scope' | 'source'>, did?: string) =>
    call<Catalog>('mobile_scenes', { input: { op: 'catalog', home, scope, source, did } }),
  xiaomi: (link: string) => call<void>('open_xiaomi', { link }),
  fingerprint: (host: string, port: number) =>
    call<{ fingerprint: string; algorithm: string }>('nas_fingerprint', { host, port }),
  probe: (target: Target) => call<Probe>('nas_probe', { target }),
  install: (target: Target) => call<Plan>('nas_install', { target }),
  maintain: (target: Target) => call<{ endpoint: string }>('nas_maintain', { target }),
  manual: (host: string, port: number) => call<Plan>('nas_manual', { host, port }),
  compose: (content: string) => call<boolean>('export_compose', { content }),
  save: (content: string) => call<boolean>('export_draft', { content }),
  status: (passive = false) => call<Service>('service_status', { passive }),
  start: () => call<Service>('start_local'),
  connect: (endpoint: string, token: string) =>
    call<Service>('connect_with_password', { endpoint, token: token || undefined }),
  disconnect: () => call<Service>('disconnect_service'),
  editor: (session: string, method: string, params: unknown) =>
    call<unknown>('editor_call', { session, method, params }),
  rules: () => call<{ graphs: Rule[] }>('list_graphs'),
  graph: (id: string) => call<{ graph: Graph }>('get_graph', { id }),
  devices: () => call<{ devices: Device[]; automation?: Record<string, unknown> }>('list_devices'),
  device: (did: string) => call<unknown>('get_device', { did }),
  agents: () => call<Agents>('detect_agents'),
  compare: ({ before, after, scenario }: Draft) =>
    call<Comparison>('compare_rules', { before, after, scenario }),
}
