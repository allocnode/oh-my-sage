// The Xiaomi app and Geek mode do not share a rule format. Read only the
// fields needed by the viewer, including mijia-control's scene list envelope
// and the scene inventory exported by the CLI.
type Row = Record<string, unknown>

function row(value: unknown): value is Row {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function text(value: unknown) {
  if (typeof value === 'string') return value.trim()
  return Number.isSafeInteger(value) ? String(value) : ''
}

function identity(...values: unknown[]) {
  const ids = values.filter((v) => v != null && v !== '').map(text)
  if (ids.some((v) => !v || v !== ids[0])) throw Error('conflicting_identity')
  return ids[0] ?? ''
}

function step(v: unknown) {
  if (!row(v)) return { label: text(v), device: '', address: '' }
  const params = Array.isArray(v.params) && v.params.length === 1 ? v.params[0] : v.params
  const details = row(params) ? params : v
  return {
    label: text(v.name ?? v.desc ?? v.description ?? v.method ?? v.type),
    device: text(details.did ?? v.did),
    address: [details.siid, details.piid ?? details.aiid ?? details.eiid].map(text).filter(Boolean).join('/'),
  }
}

function steps(values: unknown) {
  return Array.isArray(values) ? values.map(step) : []
}

function parseScene(value: unknown) {
  if (!row(value)) throw Error('invalid_scene')
  const raw = value.raw_data ?? value
  if ([raw, value].some((v) => row(v) && ('nodes' in v || 'graph' in v || 'did' in v)) || !row(raw))
    throw Error('wrong_source')
  const home = identity(value.home_id, value.home, raw.home_id)
  const id = identity(value.scene_id, value.automation_id, raw.scene_id, raw.automation_id, raw.id)
  if (!id || (!home && !text(value.scene_id ?? value.automation_id ?? raw.scene_id ?? raw.automation_id)))
    throw Error('invalid_scene')
  const name = text(value.name ?? raw.name)
  const conditions = steps(raw.conditions ?? raw.condition_list)
  const actions = steps(raw.actions ?? raw.action_list)
  const enabled = raw.enabled ?? raw.enable ?? value.enabled ?? value.enable
  return {
    id,
    name,
    home,
    conditions,
    actions,
    enabled:
      typeof enabled === 'boolean' ? enabled : enabled === 1 ? true : enabled === 0 ? false : undefined,
    actionCount: actions.length || (Number.isSafeInteger(value.actionCount) ? Number(value.actionCount) : 0),
    devices: Array.isArray(value.devices) ? value.devices.map(text).filter(Boolean) : [],
  }
}

export function appScenes(input: unknown) {
  if (row(input) && input.success === false) throw Error('failed_export')
  const entries = row(input)
    ? (input.scenes ?? input.automations ?? (input.success === true ? input.data : [input]))
    : input
  if (!Array.isArray(entries)) throw Error('invalid_scene_list')
  return entries.map(parseScene)
}

export type AppScene = ReturnType<typeof parseScene>
