// Use a synthetic origin, never a live server. Node supplies only the three
// known rehearsal files to the real offline CLI, with no hub configuration.
import { chromium } from '@playwright/test'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import { resolve, basename, extname } from 'node:path'
import { execFileSync } from 'node:child_process'
import assert from 'node:assert/strict'

const cli = process.env.SAGE_TEST_CLI
if (!cli) throw Error('Set SAGE_TEST_CLI to a compiled mijia-geek-mcp executable')
const output = resolve('../../.private/desktop-check')
await mkdir(output, { recursive: true })
const browser = await chromium.launch({ channel: process.env.TEST_BROWSER || undefined })
try {
  const page = await browser.newPage({
    locale: 'zh-CN',
    viewport: { width: 1220, height: 800 },
    reducedMotion: 'reduce',
    colorScheme: 'light',
  })
  page.setDefaultTimeout(10000)
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  await page.exposeFunction('compareOffline', async ({ before, after, scenario }) => {
    const files = ['before', 'after', 'scenario'].map((name) => resolve(output, name + '.json'))
    await Promise.all([before, after, scenario].map((v, i) => writeFile(files[i], JSON.stringify(v))))
    const report = JSON.parse(
      execFileSync(cli, ['rules', 'compare', ...files, '--json'], { encoding: 'utf8', windowsHide: true }),
    )
    assert.equal(report.execute, false)
    return report
  })
  await page.exposeFunction('jointOffline', async ({ graphs, scenario }) => {
    const files = ['graphs', 'scenario'].map((name) => resolve(output, name + '.json'))
    await Promise.all([graphs, scenario].map((v, i) => writeFile(files[i], JSON.stringify(v))))
    const report = JSON.parse(
      execFileSync(cli, ['rules', 'simulate', ...files, '--json'], { encoding: 'utf8', windowsHide: true }),
    )
    assert.equal(report.execute, false)
    return report
  })
  await page.addInitScript(() => {
    window.isTauri = true
    window.__TAURI_INTERNALS__ = {
      transformCallback: (fn) => {
        window.sendWorker = fn
        return 1
      },
      invoke: async (command, args) => {
        if (command === 'watch_worker') return
        if (command === 'discover_services') {
          if (location.search === '?launch')
            await new Promise((resolve) => {
              window.completeDiscovery = resolve
            })
          const endpoint = 'http://192.168.1.12:13790/mcp'
          return {
            hosts: ['192.168.1.12'],
            services: [endpoint],
            configured: [{ endpoint, source: 'Codex', canConnect: true }],
          }
        }
        if (command === 'connect_with_password') {
          if (args.token !== 'fixture-password') throw Error('unexpected input')
          window.testEndpoint = args.endpoint
          throw Error('invalid_password')
        }
        if (command === 'pair_service') {
          if (args.password === 'fixture-nas-password' && args.code === 'fixture-code') {
            window.testPairEndpoint = args.endpoint
            throw Error('unavailable')
          }
          if (args.code !== 'fixture-code' || args.password !== undefined) throw Error('unexpected input')
          throw Error('pair_rejected')
        }
        if (command === 'nas_manual')
          return {
            project: 'fixture',
            pairCode: 'fixture-code',
            endpoint: 'http://192.168.1.12:13790/mcp',
            yaml: 'services: {}',
          }
        if (command === 'export_compose') return true
        if (command === 'restore_service') {
          const connected = !!sessionStorage.getItem('pair-test')
          return {
            mode: 'shared',
            connected,
            responsive: connected,
            endpoint: 'http://192.168.1.12:13790/mcp',
          }
        }
        if (command === 'account_step') {
          if (args.op === 'options') return { status: 'ready', desktop: false, reuse: false }
          if (args.op === 'invite') {
            if (sessionStorage.getItem('pair-test') === 'legacy') throw Error('setup_unsupported')
            return { code: '11111111-1111-4111-8111-111111111111', expiresIn: 300 }
          }
          if (args.op === 'begin')
            return {
              status: 'pending',
              attempt: 'fixture',
              qr: 'https://account.xiaomi.com/fixture',
              expiresIn: 120,
            }
          if (args.op === 'wait') return new Promise(() => {})
          if (args.op === 'cancel') return { status: 'cancelled' }
        }
        if (command === 'open_xiaomi') {
          window.testOfficialLink = args.link
          return
        }
        if (command === 'compare_rules') return window.compareOffline(args)
        if (command === 'service_status') return { mode: 'offline', connected: false, responsive: false }
        if (command === 'detect_agents') return { cli: false, agents: window.testAgents || [] }
        if (command === 'assistant_quota')
          return {
            remaining: 72,
            source: 'fixture',
            windows: [
              { name: '5h', remaining: 72 },
              { name: '7d', remaining: 96 },
            ],
          }
        if (command === 'agent_models')
          return [
            {
              id: 'demo',
              name: 'Demo',
              contextWindow: 128000,
              efforts: ['low', 'medium', 'high'],
              defaultEffort: 'medium',
              summary: true,
              verbosity: true,
              fast: true,
            },
          ]
        throw Error('Not an offline command')
      },
    }
  })
  await page.route('**/*', async (r) => {
    const u = new URL(r.request().url())
    if (u.origin !== 'https://sage.invalid') return r.abort()
    const name = basename(u.pathname) || 'index.html'
    const file = resolve('dist', u.pathname.startsWith('/assets/') ? 'assets' : '', name)
    const type = {
      '.html': 'text/html',
      '.js': 'text/javascript',
      '.css': 'text/css',
      '.svg': 'image/svg+xml',
      '.png': 'image/png',
    }[extname(name)]
    if (!type) return r.abort()
    await r.fulfill({ body: await readFile(file), contentType: type + ';charset=utf-8' })
  })
  const snap = async (name) => {
    await page.waitForFunction(
      () =>
        document.fonts.status === 'loaded' &&
        getComputedStyle(document.querySelector('.viewport')).opacity === '1' &&
        [...document.querySelectorAll('.outcome')].every((el) => getComputedStyle(el).opacity === '1'),
    )
    await page.waitForFunction(() =>
      innerWidth < 640
        ? !document.querySelector('.shell > aside')
        : document.querySelector('.shell > aside')?.offsetHeight === innerHeight,
    )
    await page.evaluate(() =>
      Promise.all(
        document
          .getAnimations()
          .filter((a) => a.effect?.getTiming().iterations !== Infinity)
          .map((a) => a.finished.catch(() => null)),
      ),
    )
    await page.screenshot({ path: resolve(output, name + '.png'), animations: 'disabled' })
    assert.equal(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth > innerWidth ||
          document.querySelector('.viewport').scrollWidth > document.querySelector('.viewport').clientWidth,
      ),
      false,
    )
  }
  const button = (name) => page.getByRole('button', { name, exact: true })
  await page.goto('https://sage.invalid/?launch')
  await page.locator('#launch[data-stage=discover]').waitFor()
  assert(await page.locator('#root').evaluate((el) => el.inert))
  await page.screenshot({ path: resolve(output, 'opening.png') })
  await page.evaluate(() => window.completeDiscovery())
  await page.locator('#launch').waitFor({ state: 'detached' })
  assert(!(await page.locator('#root').evaluate((el) => el.inert)))
  await page.goto('https://sage.invalid/')
  await button('先体验一下').waitFor()
  await page.getByText('在本机运行', { exact: true }).waitFor()
  await page.waitForFunction(() => getComputedStyle(document.querySelector('.wizard')).opacity === '1')
  await page.screenshot({ path: resolve(output, 'welcome.png') })
  await page.getByText('来自 Codex 的配置').waitFor()
  await button('使用其他服务').click()
  const address = page.getByLabel('电脑或 NAS 的地址')
  const password = page.getByLabel('访问密码', { exact: true })
  assert.equal(await address.inputValue(), 'http://192.168.1.12:13790/mcp')
  await password.fill('fixture-password')
  await address.fill('192.168.1.12')
  await button('连接').click()
  await page.getByRole('alert').filter({ hasText: '访问密码不正确' }).waitFor()
  assert.equal(await page.evaluate(() => window.testEndpoint), 'http://192.168.1.12:3790')
  await address.press('End')
  await address.pressSequentially(':13790')
  assert.equal(await password.inputValue(), 'fixture-password')
  assert.equal(await page.getByRole('alert').count(), 0)
  await page.waitForFunction(() => getComputedStyle(document.querySelector('.wizard')).opacity === '1')
  await page.screenshot({ path: resolve(output, 'password.png') })
  await page.getByText('高级选项').click()
  await button('使用一次性配对码').click()
  await page.getByLabel('一次性配对码', { exact: true }).fill('fixture-code')
  await button('连接').click()
  await page.getByRole('alert').filter({ hasText: '服务未接受配对码' }).waitFor()
  await button('返回').click()
  await page.getByText('安装到 NAS', { exact: true }).click()
  await page.getByRole('combobox', { name: '安装方式' }).click()
  await page.getByRole('option', { name: '导入 Compose 文件' }).click()
  await button('保存部署文件').click()
  await button('服务已启动，设置访问密码').click()
  await page.getByLabel('确认访问密码', { exact: true }).waitFor()
  await page.setViewportSize({ width: 850, height: 580 })
  await page.waitForFunction(() => getComputedStyle(document.querySelector('.wizard')).opacity === '1')
  await page.screenshot({ path: resolve(output, 'new-nas.png') })
  await password.fill('fixture-nas-password')
  await page.getByLabel('确认访问密码', { exact: true }).fill('fixture-nas-password')
  await button('设置密码并继续').click()
  await button('如果已设置成功，用此密码重新连接').waitFor()
  assert.equal(await page.evaluate(() => window.testPairEndpoint), 'http://192.168.1.12:13790/mcp')
  await page.setViewportSize({ width: 1220, height: 800 })
  await button('先体验一下').click()
  await button('试试走廊灯预演').waitFor()
  await snap('light')
  await button('试试走廊灯预演').click()
  await page.locator('.timeline').waitFor({ timeout: 4800 })
  const cells = await page.locator('tbody tr td:first-child').allTextContents()
  console.log(cells)
  assert.equal(cells.length, 3)
  assert.deepEqual(cells, ['D+1 00:01:00', 'D+1 00:04:00', 'D+1 00:07:00'])
  await snap('simulation')
  await button('在对话中讨论').click()
  await page.locator('.changes .timeline').waitFor()
  await snap('split')
  await page.setViewportSize({ width: 850, height: 580 })
  await button('修改对比').click()
  await page.locator('.changes').waitFor()
  await page.locator('.bar').getByRole('button', { name: '返回对话' }).click()
  await page.setViewportSize({ width: 390, height: 500 })
  for (const name of ['切换侧栏', '修改对比']) {
    await button(name).click()
    const sheet = page.getByRole('dialog')
    await sheet.waitFor()
    if (name === '修改对比') await sheet.locator('.timeline').waitFor()
    await snap(name === '切换侧栏' ? 'drawer' : 'bottom-panel')
    const rect = await sheet.boundingBox()
    assert(rect && rect.x >= 0 && rect.y >= 0 && rect.x + rect.width <= 390 && rect.y + rect.height <= 500)
    await page.keyboard.press('Escape')
    await sheet.waitFor({ state: 'hidden' })
  }
  assert(await page.locator('textarea').inputValue())
  await page.setViewportSize({ width: 1220, height: 800 })
  await button('规则预演').click()
  await page.locator('.timeline').waitFor()
  await button('切换主题').click()
  await page.setViewportSize({ width: 850, height: 580 })
  await snap('narrow')
  await button('新对话').click()
  await snap('dark')
  await page.evaluate(() => {
    window.testAgents = ['codex', 'opencode', 'agy', 'grok'].map((id) => ({
      id,
      callable: true,
      installed: true,
    }))
  })
  await button('助手').click()
  await button('OpenCode').click()
  await button('默认模型').click()
  await page.getByRole('button', { name: /^Demo 128,000$/ }).click()
  await button('剩余额度 72%').click()
  await page.locator('.meter-tip').getByText('96%').waitFor()
  await snap('quota')
  await page.keyboard.press('Escape')
  await page.locator('.quick-meter').last().click()
  await page
    .locator('.meter-tip')
    .getByText(/128,000/)
    .waitFor()
  await page.keyboard.press('Escape')
  await page.locator('.quick-active').click()
  await page.locator('.quick-track button').last().click()
  assert.match(await page.locator('.quick-active').innerText(), /高/)
  await page.keyboard.press('Escape')
  await page.locator('.quick-pill').first().click()
  await button('助手与 API 设置').click()
  await page.getByRole('dialog').waitFor()
  await button('Grok Build').click()
  await button('Codex').click()
  await button('选择模型').click()
  await page.getByRole('button', { name: /^Demo 128,000$/ }).click()
  await page.getByText('更多参数', { exact: true }).click()
  await page.getByLabel('思考强度').selectOption('high')
  await snap('model')
  await page.setViewportSize({ width: 1024, height: 900 })
  await snap('model-wide')
  await page.keyboard.press('Escape')
  await button('服务与 Agent').click()
  await page.locator('.settings').first().waitFor()
  await snap('service')
  await page.evaluate(() => {
    localStorage.setItem('sage.setup.v1', 'nas')
    localStorage.setItem('sage.remembered-service.v1', 'fnos')
  })
  await page.reload()
  await page.getByRole('heading', { name: '米家登录到飞牛' }).waitFor()
  await page.getByAltText('米家 App').evaluate((img) => img.decode())
  await button('米家 App 扫码').click()
  await page.waitForFunction(
    () =>
      document.querySelector('.qr-paper svg') &&
      getComputedStyle(document.querySelector('.wizard')).opacity === '1',
  )
  await page.screenshot({ path: resolve(output, 'fn-login.png') })
  await button('验证码登录').click()
  await page.getByText(/在小米官网选择手机号登录/).waitFor()
  assert.equal(await page.evaluate(() => window.testOfficialLink), 'https://account.xiaomi.com/fixture')
  await button('取消登录').click()
  await button('米家 App 扫码').waitFor()
  for (const kind of ['legacy', 'current']) {
    await page.evaluate((value) => {
      localStorage.setItem('sage.setup.v1', 'nas')
      sessionStorage.setItem('pair-test', value)
    }, kind)
    await page.reload()
    await button('服务与 Agent').click()
    await button('配对新电脑').click()
    await button('复制地址').waitFor()
    assert.equal(await page.locator('.settings .details code').first().textContent(), '192.168.1.12:13790')
    if (kind === 'legacy') {
      await page.getByText(/不支持配对码/).waitFor()
      assert.equal(await button('重新生成配对码').count(), 0)
    } else {
      await button('重新生成配对码').waitFor()
      await page.getByText(/5 分钟内有效/).waitFor()
    }
    await snap('pair-' + kind + '-narrow')
    await page.setViewportSize({ width: 1220, height: 800 })
    await page.locator('.viewport').evaluate((view) => view.scrollTo(0, 0))
    await snap('pair-' + kind)
    await page.setViewportSize({ width: 850, height: 580 })
    await button('收起').click()
    await button('配对新电脑').waitFor()
  }
  // Exercise the real editor at desktop and minimum window sizes. The only
  // writes here are to the captured synthetic edit, never the account bridge.
  await page.evaluate(() => {
    const previous = window.__TAURI_INTERNALS__.invoke
    const home = { id: 'fixture', name: '演示家庭' }
    const devices = ['客厅', '餐厅', '主卧', '次卧', '书房'].map((room, i) => ({
      did: 'ac-' + i,
      name: room + '空调',
      model: 'fixture.aircondition',
      room,
      triggers: [],
      actions: [
        { id: 'power', code: 1, name: '打开空调', field: 'p.2.1', setting: true },
        { id: 'heat', code: 2, name: '打开制热', field: 'p.2.2', setting: 1 },
        {
          id: 'temp',
          code: 3,
          name: '设定指定温度',
          field: 'p.2.4',
          setting: 24,
          range: { min: 16, max: 32, step: 1, unit: 'celsius' },
        },
      ],
    }))
    const actions = devices.flatMap((d) =>
      d.actions.map(({ field, setting }) => ({
        did: d.did,
        device: d.name,
        field,
        setting,
        label: 'set_properties',
      })),
    )
    const scene = {
      id: '1',
      revision: 'fixture',
      name: '冬日回家',
      manual: true,
      enabled: false,
      actions,
      triggers: [{ label: 'user.click' }],
      conditions: [],
      otherwise: [],
    }
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command !== 'mobile_scenes') return previous(command, args)
      switch (args.input.op) {
        case 'list':
          return {
            status: 'ok',
            source: 'desktop',
            scope: 'offline',
            home: home.id,
            homes: [home],
            scenes: [scene],
          }
        case 'catalog':
          return { status: 'ok', devices }
        case 'update':
          window.capturedEdit = args.input
          return { status: 'ok' }
        default:
          throw Error('unexpected command')
      }
    }
  })
  await page.setViewportSize({ width: 1220, height: 800 })
  await button('自动化').click()
  await page.getByRole('tab', { name: '手机米家 App' }).click()
  await page.getByText('冬日回家', { exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.locator('.step-summary').first().waitFor()
  assert.equal(await dialog.locator('.step-summary').count(), 5)
  assert.equal(await dialog.locator('.device-tile').count(), 5)
  assert(!(await dialog.innerText()).includes('set_properties'))
  await snap('mobile-editor')
  await button('编辑设备动作 客厅空调').click()
  assert.equal(await dialog.getByRole('slider').inputValue(), '24')
  await button('调高温度').click()
  await page.setViewportSize({ width: 390, height: 500 })
  await snap('mobile-temperature')
  assert(await button('完成修改').isVisible())
  await button('完成修改').click()
  await button('保存到米家').click()
  await dialog.waitFor({ state: 'hidden' })
  const edited = await page.evaluate(() => window.capturedEdit)
  assert.deepEqual(
    edited.actions,
    Array.from({ length: 15 }, (_, index) =>
      index === 2 ? { did: 'ac-0', index, card: 'temp', setting: 25 } : { index },
    ),
  )
  // A real graph opens straight into rehearsal. A false reading is valid,
  // the user can override it and a retry must preserve the override.
  await page.evaluate(() => {
    const previous = window.__TAURI_INTERNALS__.invoke
    const lamp = { did: 'fixture-light', siid: 2, piid: 1 }
    const devices = [
      {
        did: lamp.did,
        name: '走廊壁灯',
        properties: [{ ...lamp, name: 'on', dtype: 'bool', value: false, source: 'hub' }],
      },
    ]
    devices.push({
      did: 'fixture-night',
      name: '小夜灯',
      properties: [{ ...lamp, did: 'fixture-night', name: 'on', dtype: 'bool', value: false, source: 'hub' }],
    })
    const graph = {
      id: 'entry',
      cfg: { id: 'entry', enable: true, userData: { name: '走廊灯延时关闭' } },
      nodes: [
        {
          id: 'lightOn',
          type: 'deviceInput',
          props: { ...lamp, dtype: 'bool', preload: true, operator: '=', v1: true },
          outputs: { output: ['hold.input'] },
        },
        { id: 'hold', type: 'statusLast', props: { timeout: 5000 }, outputs: { output: ['off.trigger'] } },
        { id: 'off', type: 'deviceOutput', props: { ...lamp, value: false }, outputs: { output: [] } },
      ],
    }
    const other = {
      id: 'night',
      cfg: { id: 'night', enable: true, userData: { name: '熄灯后打开小夜灯' } },
      nodes: [
        {
          id: 'lightOn',
          type: 'deviceInput',
          props: { ...lamp, dtype: 'bool', operator: '=', v1: false },
          outputs: { output: ['off.trigger'] },
        },
        {
          id: 'off',
          type: 'deviceOutput',
          props: { ...lamp, did: 'fixture-night', value: true },
          outputs: { output: [] },
        },
      ],
    }
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === 'list_graphs')
        return { graphs: [graph, other].map((g) => ({ id: g.id, name: g.cfg.userData.name, enable: true })) }
      if (command === 'joint_rehearsal') return window.jointOffline(args)
      if (command === 'get_graph' && args.id === other.id) return { graph: other }
      if (command === 'get_graph' && args.id === graph.id) return { graph }
      if (command === 'home_read' && ['mijia_get_device', 'mijia_get_properties'].includes(args.name))
        return { devices }
      return previous(command, args)
    }
  })
  await page.setViewportSize({ width: 1220, height: 800 })
  await page.getByRole('tab', { name: '米家极客版' }).click()
  await page.getByText('走廊灯延时关闭', { exact: true }).click()
  await page.getByText('中枢读取', { exact: true }).waitFor()
  const forecast = page.locator('.forecast-body')
  await forecast.getByText(/不会操作设备/).waitFor()
  await page.locator('.starting-states').getByRole('button', { name: '开', exact: true }).click()
  await forecast.getByText('5 秒后').waitFor()
  await button('刷新状态').click()
  await forecast.getByText('关闭走廊壁灯').waitFor()
  await snap('hub-rehearsal')
  await button('联合预演').click()
  await dialog.getByRole('checkbox', { name: '熄灯后打开小夜灯' }).check()
  await dialog.getByRole('button', { name: /设置模拟场景/ }).click()
  await button('开始预演').click()
  await dialog.getByText('预计执行 · 2').waitFor()
  assert.deepEqual(await dialog.locator('section > ol > li strong').allTextContents(), [
    '走廊灯延时关闭',
    '熄灯后打开小夜灯',
  ])
  await snap('joint')
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 390, height: 540 })
  await button('模拟场景').click()
  await button('查看执行过程').click()
  await dialog.getByRole('tab', { name: '执行过程' }).click()
  assert(!/lightOn|missing_|deviceInput/.test(await dialog.innerText()))
  await snap('hub-trace')
  assert.deepEqual(errors, [])
  console.log('Offline browser exercise passed')
} finally {
  await browser.close()
}
