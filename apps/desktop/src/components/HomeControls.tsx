import { useRef, useState, type ReactNode } from 'react'
import { DeviceArt } from './DeviceArt'
import { PropertyChoices } from './PropertyChoices'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { native } from '@/lib/native'
import { errorLabel, type Device, type Text } from '@/lib/model'
import {
  healthReasons,
  isCamera3Pro,
  object,
  property,
  rows,
  text,
  value,
  type Data,
  type Intent,
  type Supports,
} from '@/lib/home'

type ActionProps = { t: Text; preview: Intent }
type Plan = { token: string; report: Data; summary: string; name: string }
const calibrationPath = (t: Text) =>
  t(
    '手机米家 App → 打开这台摄像机 → 设置 → 摄像机设置 → 云台校准',
    'Xiaomi Home → Open this camera → Settings → Camera settings → Pan/tilt calibration',
  )

function receipt(t: Text, name: string, result: Data) {
  if (name === 'device_preferences') return t('已保存服务端偏好。', 'Preferences saved on the service.')
  const row = rows(result.items ?? result.changes)[0] ?? object(result.change)
  const status = text(row.status ?? result.status)
  if (status === 'mismatch')
    return (
      t('设备读回的状态与设置不一致。', 'Device state differs from the requested value.') +
      (row.actual == null ? '' : t('实际值：', 'Actual value: ') + value(row.actual, t))
    )
  if (status === 'verified' || status === 'unchanged') return t('已核实设备状态。', 'Device state verified.')
  if (status === 'sent' || status === 'accepted')
    return t('已下发，尚未确认实际效果。请核对设备。', 'Sent. Check the device to verify the result.')
  if (['denied', 'rejected', 'skipped', 'cooldown', 'property_changed'].includes(status))
    return t('未执行。请重新核对设备状态和权限。', 'Not applied. Check device status and permissions.')
  return errorLabel(t, 'write_unknown')
}

// Keep the confirmation outside the editable form. The second step only sends
// a one-use nonce. Edits or route changes cannot change a pending command.
export function Review({
  t,
  lock,
  children,
}: {
  t: Text
  lock: (v: boolean) => void
  children: (preview: Intent) => ReactNode
}) {
  const [plan, show] = useState<Plan>()
  const [reply, result] = useState('')
  const [busy, wait] = useState(false)
  const active = useRef(false)
  const [revision, refresh] = useState(0)
  async function run(f: () => Promise<void>) {
    if (active.current) return
    active.current = true
    wait(true)
    lock(true)
    try {
      await f()
    } finally {
      active.current = false
      wait(false)
      lock(false)
    }
  }
  const preview: Intent = (name, args, summary) =>
    void run(async () => {
      try {
        const data = await native.preview(name, args)
        if (!data?.token) throw Error('preview_rejected')
        show({ ...data, name, summary })
      } catch (e) {
        result(name === 'calibrate_camera' ? errorLabel(t, e) + ' ' + calibrationPath(t) : errorLabel(t, e))
      }
    })
  const deliver = (request: Plan) =>
    void run(async () => {
      show(undefined)
      try {
        const outcome = await native.confirm(request.token)
        result(receipt(t, request.name, outcome))
        refresh((v) => v + 1)
      } catch (e) {
        const code = e instanceof Error ? e.message : String(e)
        result(
          errorLabel(
            t,
            ['preview_expired', 'preview_unauthorized', 'preference_unconfirmed'].includes(code)
              ? code
              : 'write_unknown',
          ),
        )
      }
    })
  function response() {
    if (busy)
      return (
        <p className="subtle" role="status">
          {t('正在等待服务回复…', 'Waiting for a response…')}
        </p>
      )
    if (reply)
      return (
        <div className="home-content">
          <p role="status">{reply}</p>
          <Button variant="outline" onClick={() => result('')}>
            {t('返回', 'Back')}
          </Button>
        </div>
      )
    if (!plan) return null
    const change = object(plan.report.change),
      sync = object(rows(plan.report.items)[0]?.zoomSync)
    return (
      <section data-od-id="control-review" className="home-confirm">
        <h3>{t('确认这次操作', 'Review this change')}</h3>
        <p>{plan.summary}</p>
        {change.before != null && (
          <p>
            {t('当前值', 'Current')} · {value(change.before, t)}
          </p>
        )}
        {sync.value != null && (
          <p>
            {t('会先同步归位倍率', 'Home zoom will also change to')} · {value(sync.value, t)}
          </p>
        )}
        <p className="subtle">
          {plan.name === 'device_preferences'
            ? t('只改服务端偏好。', 'Changes service preferences only.')
            : t(
                '确认后会操作真实设备。预览 60 秒内有效。',
                'Confirmation operates a real device. This preview expires in 60 seconds.',
              )}
        </p>
        <div className="home-menu">
          <Button variant="outline" onClick={() => show(undefined)}>
            {t('取消', 'Cancel')}
          </Button>
          <Button onClick={() => deliver(plan)}>{t('确认执行', 'Confirm action')}</Button>
        </div>
      </section>
    )
  }
  return (
    <>
      <div key={revision} hidden={busy || !!plan || !!reply}>
        {children(preview)}
      </div>
      {response()}
    </>
  )
}

type FieldProps = {
  t: Text
  label: string
  options?: [string, number | boolean][]
  limits?: Data
  submit: (v: string | number | boolean) => void
}
function Target({ t, label, options, limits, submit }: FieldProps) {
  const [raw, change] = useState('')
  const speech = !!limits?.maxChars
  return (
    <form
      className="home-field"
      onSubmit={(e) => {
        e.preventDefault()
        if (!raw.trim()) return
        submit(options ? options[Number(raw)][1] : speech ? raw : Number(raw))
      }}
    >
      {options && options.length <= 6 ? (
        <div className="compact-choices">
          <span>{label}</span>
          <PropertyChoices
            labels={options.map(([name]) => name)}
            label={label}
            selected={raw === '' ? -1 : Number(raw)}
            change={(i) => change(String(i))}
          />
        </div>
      ) : (
        <label>
          {label}
          {options ? (
            <select required value={raw} onChange={(e) => change(e.target.value)}>
              <option value="" disabled>
                {t('请选择', 'Choose')}
              </option>
              {options.map(([label], i) => (
                <option key={i} value={i}>
                  {label}
                </option>
              ))}
            </select>
          ) : (
            <Input
              required
              type={speech ? 'text' : 'number'}
              value={raw}
              maxLength={speech ? 256 : undefined}
              placeholder={
                speech
                  ? t('播报内容', 'Announcement')
                  : [text(limits?.min), text(limits?.max)].filter(Boolean).join(' – ')
              }
              min={text(limits?.min)}
              max={text(limits?.max)}
              onChange={(e) => change(e.target.value)}
            />
          )}
        </label>
      )}
      <Button size="sm" type="submit" variant="outline" disabled={!raw.trim()}>
        {t('预览', 'Preview')}
      </Button>
    </form>
  )
}
const switches = (t: Text, offOnly = false): [string, boolean][] =>
  offOnly
    ? [[t('关', 'Off'), false]]
    : [
        [t('开', 'On'), true],
        [t('关', 'Off'), false],
      ]
export function Controls({
  device,
  data,
  t,
  preview,
}: {
  device: Device
  data: Data
  t: Text
  preview?: Intent
}) {
  const did = device.did
  const d = rows(data.devices).find((r) => r.did === did)
  const title = (device.name || did) + ' · ' + did
  const ports = [...rows(d?.properties), ...rows(d?.actions)]
  if (!d || !ports.length) return <p>{t('尚无受支持的本地控制。', 'No supported local controls.')}</p>
  return (
    <>
      <p className="subtle">
        {t(
          '只显示服务支持的动作。预览时不会改变设备。',
          'Showing supported actions. Preview leaves devices unchanged.',
        )}
      </p>
      {ports.map((row, i) => {
        const id = property(row),
          action = row.aiid != null
        const label = (text(row.desc) || text(row.name) || t('接口', 'Capability')) + ' · ' + id
        const limits = object(row.limits)
        if (!preview || row.allowed !== true || !id)
          return (
            <div key={i} className="home-row">
              <span>{label}</span>
              <small>{t('未授权或不可用', 'Unavailable or not authorized')}</small>
            </div>
          )
        const send = (x?: string | number | boolean) => {
          const item = action
            ? { device: did, action: id, in: x === undefined ? [] : [x] }
            : { device: did, property: id, value: x }
          preview(
            'control',
            { items: [item] },
            title + ' · ' + label + (x === undefined ? '' : ' → ' + value(x, t)),
          )
        }
        if (action && !limits.maxChars)
          return (
            <div className="home-row" key={i}>
              <span>{label}</span>
              <Button variant="outline" size="sm" onClick={() => send()}>
                {t('预览', 'Preview')}
              </Button>
            </div>
          )
        const choices: [string, number][] = rows(row.list).flatMap((v) =>
          typeof v.value === 'number' ? [[text(v.description) || String(v.value), v.value]] : [],
        )
        return (
          <div key={i}>
            {limits.contentMayRequireNetwork === true && (
              <p className="subtle">
                {t('语音合成可能需要联网。', 'Speech synthesis may require internet access.')}
              </p>
            )}
            <Target
              t={t}
              label={label}
              limits={limits}
              submit={send}
              options={
                row.dtype === 'bool'
                  ? switches(t, limits.only === false)
                  : choices.length
                    ? choices
                    : undefined
              }
            />
          </div>
        )
      })}
    </>
  )
}
export function climateLabels(t: Text) {
  const labels = {
    power: t('开关', 'Power'),
    temperature: t('目标温度', 'Target temperature'),
    mode: t('模式', 'Mode'),
    fan: t('风速', 'Fan speed'),
  }
  const names = {
    mode: [t('制冷', 'Cool'), t('制热', 'Heat'), t('送风', 'Fan'), t('除湿', 'Dry')],
    fan: [t('自动', 'Auto'), t('低', 'Low'), t('中', 'Medium'), t('高', 'High')],
  }
  const format = (key: string, x: unknown) =>
    key === 'temperature' && typeof x === 'number'
      ? x + ' °C'
      : (key === 'mode' || key === 'fan') && typeof x === 'number'
        ? (names[key][x] ?? '—')
        : value(x, t)
  return { labels, names, format }
}
export function Climate({ t, data, preview }: ActionProps & { data: Data }) {
  const devices = rows(data.devices)
  if (!devices.length) return <p>{t('没有已绑定的空调内机。', 'No paired indoor units.')}</p>
  const { labels, names, format } = climateLabels(t)
  return (
    <>
      {devices.map((d) => {
        const unit = text(d.name)
        const allowed = Array.isArray(d.allowed) ? d.allowed : []
        return (
          <details className="home-unit" key={unit}>
            <summary>
              <DeviceArt name={unit} model="aircondition" size={42} />
              <b>{unit}</b>
              <span>
                {d.online === false
                  ? t('不可达', 'Unreachable')
                  : [
                      format('power', d.power),
                      format('mode', d.mode),
                      format('temperature', d.temperature),
                    ].join(' · ')}
              </span>
            </summary>
            {Object.entries(labels).map(([key, name]) => {
              const label = name + ' · ' + format(key, d[key])
              if (!unit || !allowed.includes(key) || d.online === false)
                return (
                  <div key={key} className="home-row">
                    {label}
                    <small>{t('只读', 'Read only')}</small>
                  </div>
                )
              return (
                <Target
                  t={t}
                  label={label}
                  key={key}
                  limits={{ min: 16, max: 32 }}
                  options={
                    key === 'power'
                      ? switches(t)
                      : key === 'fan' || key === 'mode'
                        ? names[key].map((name, i) => [name, i])
                        : undefined
                  }
                  submit={(v) =>
                    preview(
                      'climate',
                      { device: unit, property: key, value: v },
                      unit + ' · ' + name + ' → ' + format(key, v),
                    )
                  }
                />
              )
            })}
          </details>
        )
      })}
    </>
  )
}
export function Preferences({ device, data, t, preview }: ActionProps & { device: Device; data: Data }) {
  const did = device.did,
    prefs = object(object(data.devices)[did])
  const [aliases, set] = useState(Array.isArray(prefs.aliases) ? prefs.aliases.map(text).join('\n') : '')
  const options = healthReasons(t)
  const saved = Object.hasOwn(options, text(prefs.offlineReason)) ? text(prefs.offlineReason) : 'normal'
  const [reason, choose] = useState(saved)
  const target = (device.name || did) + ' · ' + did
  const groups = Object.entries(object(data.groups))
    .filter(([, v]) => {
      const dids = object(v).dids
      return Array.isArray(dids) && dids.includes(did)
    })
    .map(([name]) => name)
  const favorite = prefs.favorite === true ? t('取消收藏', 'Remove favorite') : t('加入收藏', 'Add favorite')
  return (
    <>
      <p className="subtle">
        {t(
          '仅保存在当前服务上，不会修改米家设备名。',
          'Stored on this service. Xiaomi Home names stay unchanged.',
        )}
      </p>
      {groups.length > 0 && (
        <p>
          {t('固定分组', 'Static groups')} · {groups.join(', ')}
        </p>
      )}
      <Button
        variant="outline"
        onClick={() =>
          preview(
            'device_preferences',
            { action: 'set_device', did, favorite: prefs.favorite !== true },
            target + ' · ' + favorite,
          )
        }
      >
        {favorite}
      </Button>
      <label>
        {t('别名，每行一个', 'One alias per line')}
        <textarea className="aliases" rows={3} value={aliases} onChange={(e) => set(e.target.value)} />
      </label>
      <Button
        variant="outline"
        onClick={() => {
          const list = aliases
            .split(/\r?\n/)
            .map((v) => v.trim())
            .filter(Boolean)
          preview(
            'device_preferences',
            { action: 'set_device', did, aliases: list },
            target +
              ' · ' +
              (list.length
                ? t('替换别名', 'Replace aliases') + ' → ' + list.join(', ')
                : t('清除所有别名', 'Remove all aliases')),
          )
        }}
      >
        {t('预览别名更改', 'Preview aliases')}
      </Button>
      <div className="home-field">
        <label>
          {t('健康检查', 'Health checks')}
          <select value={reason} onChange={(e) => choose(e.target.value)}>
            {Object.entries(options).map(([id, label]) => (
              <option value={id} key={id}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <Button
          size="sm"
          variant="outline"
          disabled={reason === saved}
          onClick={() =>
            preview(
              'device_preferences',
              { action: 'set_device', did, offlineReason: reason },
              target +
                ' · ' +
                t('健康检查', 'Health checks') +
                ' · ' +
                options[saved] +
                ' → ' +
                options[reason],
            )
          }
        >
          {t('预览', 'Preview')}
        </Button>
      </div>
      <p className="subtle">
        {t(
          '例外设备会单独列出，不会更改设备或自动化。',
          'Exceptions are listed separately. Devices and rules stay unchanged.',
        )}
      </p>
    </>
  )
}

export function Camera({ device, t, preview, has }: ActionProps & { device: Device; has: Supports }) {
  const [data, display] = useState<Data>()
  const [busy, wait] = useState(false)
  const [error, fail] = useState('')
  const [name, rename] = useState('')
  const did = device.did,
    title = (device.name || did) + ' · ' + did + ' · '
  const primary = isCamera3Pro(device.model)
  const pos = object(data?.position)
  async function read(op: 'position' | 'list') {
    wait(true)
    fail('')
    display(undefined)
    try {
      display(
        await native.read(op === 'position' ? 'camera_ptz' : 'camera_presets', {
          op,
          did,
        }),
      )
    } catch (e) {
      fail(errorLabel(t, e))
    } finally {
      wait(false)
    }
  }
  return (
    <fieldset className="home-content" disabled={busy}>
      {primary && (
        <section className="home-unit home-content">
          <strong>{t('云台校准', 'Pan/tilt calibration')}</strong>
          <p>
            {t(
              '云台转动后画面偏了，可以重新校准。要让镜头对准某个位置，请用「常看位」。',
              'Recalibrate if the camera drifts. To aim at a saved view, use a preset.',
            )}
          </p>
          {has('calibrate_camera') ? (
            <Button
              size="sm"
              variant="outline"
              onClick={() =>
                preview(
                  'calibrate_camera',
                  { did },
                  title + t('校准时摄像机会转动', 'Calibration rotates the camera'),
                )
              }
            >
              {t('预览云台校准', 'Preview calibration')}
            </Button>
          ) : (
            <p>
              {t(
                '当前家庭服务没提供校准，可以直接在手机上操作。',
                'Use the phone app to calibrate with this service.',
              )}
            </p>
          )}
          <p className="subtle">{calibrationPath(t)}</p>
        </section>
      )}
      {(has('camera_ptz') || has('camera_presets')) && (
        <p className="subtle">
          {t(
            '仅适用于已绑定的摄像机。读取云台位置、点动和校准可能需要小米云授权。移动后请核对实时画面。',
            'Paired cameras only. Position, nudge and calibration may need Xiaomi authorization. Check the live feed after movement.',
          )}
        </p>
      )}
      <div className="home-menu">
        {has('camera_ptz') && (
          <Button size="sm" variant="outline" onClick={() => read('position')}>
            {t('读取位置', 'Read position')}
          </Button>
        )}
        {has('camera_presets') && (
          <Button size="sm" variant="outline" onClick={() => read('list')}>
            {t('查看常看位', 'List presets')}
          </Button>
        )}
      </div>
      {primary && has('camera_ptz') && (
        <div className="home-menu">
          {Object.entries({
            left: t('左', 'Left'),
            right: t('右', 'Right'),
            up: t('上', 'Up'),
            down: t('下', 'Down'),
          }).map(([direction, label]) => (
            <Button
              key={direction}
              size="sm"
              variant="outline"
              onClick={() =>
                preview(
                  'camera_ptz',
                  { did, op: 'nudge', direction },
                  title + t('点动', 'Nudge') + ' · ' + label,
                )
              }
            >
              {t('预览点动', 'Preview nudge') + ' · ' + label}
            </Button>
          ))}
        </div>
      )}
      {busy && <p role="status">{t('读取中…', 'Reading…')}</p>}
      {error && (
        <p role="alert" className="warning">
          {error}
        </p>
      )}
      {pos.angle != null && (
        <p>
          {t('水平', 'Horizontal')} {text(pos.angle)} · {t('俯仰', 'Elevation')} {text(pos.elevation)}
        </p>
      )}
      {data && (Array.isArray(data.presets) || pos.angle != null) && has('camera_presets') && (
        <>
          <label>
            {t('常看位新名称', 'New preset name')}
            <Input maxLength={8} value={name} onChange={(e) => rename(e.target.value)} />
          </label>
          {pos.angle != null && (
            <Button
              disabled={!name.trim()}
              onClick={() =>
                preview(
                  'camera_presets',
                  {
                    did,
                    op: 'add',
                    angle: pos.angle,
                    elevation: pos.elevation,
                    name: name.trim(),
                  },
                  title + t('将当前位置保存为', 'Save position as') + ' ' + name.trim(),
                )
              }
            >
              {t('预览新增常看位', 'Preview new preset')}
            </Button>
          )}
          {rows(data.presets).map((p) => {
            const index = Number(p.index),
              item = '#' + index + ' ' + text(p.name)
            const baseHash = text(data.baseHash)
            return (
              <div className="home-row" key={index}>
                <span>{item}</span>
                <div className="home-menu">
                  <Button
                    disabled={!baseHash}
                    title={
                      !baseHash
                        ? t(
                            '请刷新常看位列表，服务需提供版本信息。',
                            'Refresh presets. A preset version is required.',
                          )
                        : undefined
                    }
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      preview(
                        'camera_presets',
                        { did, op: 'goto', index, baseHash },
                        title + t('转至', 'Move to') + ' ' + item,
                      )
                    }
                  >
                    {t('预览转至', 'Preview move')}
                  </Button>
                  {baseHash && (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={!name.trim()}
                      onClick={() =>
                        preview(
                          'camera_presets',
                          {
                            did,
                            op: 'update',
                            index,
                            baseHash,
                            name: name.trim(),
                          },
                          title + item + ' → ' + name.trim(),
                        )
                      }
                    >
                      {t('预览改名', 'Preview rename')}
                    </Button>
                  )}
                  {baseHash && index > 1 && (!primary || index > 2) && (
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() =>
                        preview(
                          'camera_presets',
                          { did, op: 'delete', index, baseHash },
                          title + t('删除常看位', 'Delete preset') + ' ' + item,
                        )
                      }
                    >
                      {t('预览删除', 'Preview delete')}
                    </Button>
                  )}
                </div>
              </div>
            )
          })}
        </>
      )}
    </fieldset>
  )
}
