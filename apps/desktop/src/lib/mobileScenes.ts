import type { Login, Text } from './model'

export type MobileStep = {
  label: string
  device?: string
  time?: string
  title?: string
  text?: string
  target?: string
  value?: boolean
  did?: string
  model?: string
  code?: number | string
  field?: string
  setting?: number | boolean | null
  bounds?: [number, number]
  delay?: number
  operator?: string
}

export type DeviceCard = {
  id: string
  name: string
  code: number
  field?: string
  setting?: number | boolean | null
  range?: { min: number; max: number; step: number; unit: string }
  operator?: string
}
export type SceneDevice = {
  did: string
  name: string
  model: string
  room: string
  actions: DeviceCard[]
  triggers: DeviceCard[]
}
export type Catalog = {
  profiles?: import('./products').ProductResult['profiles']
  devices: SceneDevice[]
  partial?: boolean
  status: string
  error?: string
}
export type Choice = { did: string; card: string; setting?: number; index?: number }

export type MobileScene = {
  id: string
  name: string
  enabled: boolean
  manual: boolean
  revision: string
  triggers: MobileStep[]
  conditions: MobileStep[]
  actions: MobileStep[]
  otherwise: MobileStep[]
}

export type MobileHome = { id: string; name: string }

export type MobileList = {
  home: string
  homes: MobileHome[]
  scope: string
  scenes: MobileScene[]
  source: 'service' | 'local' | 'desktop'
}

export type MobileEdit = {
  op: 'create' | 'update'
  id?: string
  revision?: string
  name: string
  time?: string
  triggerFrom?: { id: string; revision: string }
  triggers?: Array<Choice | { index: number }>
  enabled?: boolean
  actions?: Array<
    | Choice
    | { index: number; value?: boolean }
    | { title: string; text: string; index?: number }
    | { target: string; index?: number }
    | { from: string; revision: string; index: number; value?: boolean }
  >
}

export type Change = MobileEdit | { op: 'toggle' | 'delete'; id: string; revision: string; enabled?: boolean }
export type MobileInput =
  | { op: 'begin' | 'wait' | 'cancel' | 'forget'; attempt?: string }
  | { op: 'list'; home?: string }
  | (Change & { scope: string; home: string; source: MobileList['source'] })

export type MobileReply = Login & Partial<MobileList> & { id?: string }

export function mobileError(code: string, t: Text) {
  switch (code) {
    case 'source_changed':
      return t('米家账号已切换，请刷新后操作。', 'Xiaomi account changed. Refresh before making changes.')
    case 'conflict':
      return t(
        '手机上已修改这条规则。请关闭后重新打开，查看最新内容。',
        'This rule changed. Close and reopen it to see the latest version.',
      )
    case 'missing':
      return t(
        '米家里已找不到这条规则或家庭，请刷新列表。',
        'This home or rule is no longer available. Refresh the list.',
      )
    case 'no_home':
      return t(
        '账号里没有可同步的家庭，请先在米家 App 中创建或加入家庭。',
        'No homes found. Create or join a home in the Xiaomi Home app.',
      )
    case 'invalid':
      return t('请检查规则名称、触发条件和动作。', 'Check the name, trigger and actions.')
    case 'rejected':
      return t(
        '米家未接受这次修改，请检查家庭权限和规则内容。',
        'Xiaomi Home rejected this change. Check home permissions and the rule.',
      )
    case 'busy':
      return t('米家正在处理上一次操作，请稍后再试。', 'Xiaomi Home is busy. Try again shortly.')
    case 'unconfirmed':
      return t(
        '未确认修改结果。请先核对手机里的规则，避免重复操作。',
        'Change not confirmed. Check your phone before trying again.',
      )
    case 'xiaomi_login':
    case 'login_required':
      return t('需要重新登录米家。', 'Sign in to Xiaomi Home again.')
    case 'expired':
      return t('本次登录已过期，请重新扫码。', 'Sign-in expired. Scan a new code.')
    case 'credential_store':
      return t(
        '无法把登录信息保存到系统凭据库。',
        'Could not save the sign-in in your system credential store.',
      )
    default:
      return t('暂时无法同步，请检查网络后重试。', 'Unable to sync. Check your connection and try again.')
  }
}
