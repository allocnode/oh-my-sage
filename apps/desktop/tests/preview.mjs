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
  await page.addInitScript(() => {
    window.isTauri = true
    window.__TAURI_INTERNALS__ = {
      invoke: async (command, args) => {
        if (command === 'discover_services') {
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
        if (command === 'restore_service') return { mode: 'shared', connected: false, responsive: false }
        if (command === 'account_step') {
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
        if (command === 'detect_agents') return { cli: false, agents: [] }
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
    await page.waitForFunction(() => document.querySelector('aside').offsetHeight === innerHeight)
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
  await button('切换主题').click()
  await page.setViewportSize({ width: 850, height: 580 })
  await snap('narrow')
  await button('新对话').click()
  await snap('dark')
  await button('设置模型').click()
  await page.getByRole('dialog').waitFor()
  await snap('model')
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
  assert.deepEqual(errors, [])
  console.log('Offline browser exercise passed')
} finally {
  await browser.close()
}
