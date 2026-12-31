// Exercise the actual pinned editor and its MessagePort bridge without a
// server. Supply a local directory containing site/ (asset basenames) and
// spec/ (public MIoT templates). No copies of the vendor bundles are checked in.
import { chromium } from '@playwright/test'
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { basename, resolve } from 'node:path'
import { checkLayout } from './studio-layout.mjs'

const root = new URL('../src-tauri/src/studio/', import.meta.url)
const local = (file) => readFile(new URL(file, root), 'utf8')
const catalog = JSON.parse(await local('catalog.json'))
const cache = process.argv[2]
if (!cache) throw Error('Pass the local editor asset directory')

async function asset(name) {
  if (['index.html', 'surface.js', 'layout.js'].includes(name)) return local(name)
  assert.ok(Object.hasOwn(catalog, name), name)
  const bytes = await readFile(resolve(cache, 'site', basename(name)))
  assert.equal(createHash('sha256').update(bytes).digest('hex'), catalog[name])
  if (name.endsWith('.png')) return bytes
  let text = bytes.toString()
  const ui = name.startsWith('ai-config-v5/') && name.endsWith('.js')
  if (ui) text = text.replace('By.render(o.createElement(Ry,null))', () => mount)
  if (ui || name.startsWith('gateway/')) {
    const bindings = JSON.parse(await local(ui ? 'local-files.json' : 'gateway-bindings.json'))
    for (const [before, after] of bindings) {
      assert.equal(text.split(before).length, 2, before)
      text = text.replace(before, () => after)
    }
  }
  return text.replaceAll(
    '//cdn.cnbj1.fds.api.mi-img.com/mijia-tob/prod/ai-config/',
    name.endsWith('.css') ? '../' : './',
  )
}
const mount = (await local('mount.js')).trim()
const origin = 'https://studio.invalid'
const browser = await chromium.launch({
  channel: process.env.TEST_BROWSER || undefined,
})
try {
  const page = await browser.newPage({
    viewport: { width: 1040, height: 720 },
    locale: 'zh-CN',
  })
  page.setDefaultTimeout(4500)
  const errors = []
  page.on('pageerror', (e) => errors.push(e.message))
  const id = '1234567890123'
  const cfg = {
    id,
    enable: true,
    uiType: 'test',
    userData: { name: 'Example', lastUpdateTime: 1, tags: ['Fixture'] },
  }
  const copyId = '1234567890124'
  let logId = id
  const revision = { baseHash: 'a'.repeat(16), baseLayoutHash: 'b'.repeat(16) }
  const nodes = [
    {
      id: 'timer',
      type: 'delay',
      cfg: { name: '延时', pos: { x: 60, y: 100, width: 500, height: 160 } },
      props: { timeout: 60000 },
      inputs: { input: [] },
      outputs: { output: [] },
    },
  ]
  nodes.push({
    ...nodes[0],
    id: 'distant',
    cfg: {
      name: '走廊延时',
      pos: { x: 12000, y: 100, width: 500, height: 160 },
    },
  })
  const calls = []
  let first = true
  let failSave = true
  let failPage = true
  let blockSave
  let logTimes = [5000, 4000, 3000]
  const writes = []
  const data = {
    getDevList: { devList: {} },
    getGraphList: [cfg],
    getGraph: { id, cfg, nodes, revision },
    getVarList: {},
    getVarScopeList: ['global', 'R' + id],
    getBackupConfig: { autoBackup: false },
    setGraph: revision,
  }
  await page.exposeFunction('reply', async ({ id: key, method, params }) => {
    calls.push(method)
    if (method === 'getGraph' && first) {
      first = false
      return { id: key, error: 'unavailable' }
    }
    if (method === 'setGraph' && failSave) return { id: key, error: 'editor_conflict' }
    if (method === 'setGraph') {
      writes.push(params)
      if (params.create) {
        const copy = { ...params.cfg, id: copyId }
        data.getGraphList = [cfg, copy]
        return { id: key, value: { graphId: copyId, ...revision } }
      }
      if (blockSave) {
        blockSave.arrived.resolve()
        await blockSave.release.promise
      }
    }
    if (method === 'getGraph' && params.id === copyId)
      return {
        id: key,
        value: { id: copyId, cfg: data.getGraphList[1], nodes, revision },
      }
    if (method === 'getVarList' && params.scope === 'R' + id)
      return {
        id: key,
        value: {
          unused: { type: 'number', value: 0, userData: { name: 'Old' } },
        },
      }
    if (method === 'getLog') {
      if (params.num === 1 && failPage) return { id: key, error: 'editor_update' }
      return {
        id: key,
        value:
          params.num === 0
            ? logTimes.map((ms) => `3|${Date.now() - ms}|r|${logId}|{"enable":true}`).join('\n')
            : '',
      }
    }
    if (method === 'spec') {
      const base = basename(params.path)
      assert.ok(['service', 'property', 'device', 'action', 'event', 'property_value'].includes(base))
      return {
        id: key,
        value: JSON.parse(await readFile(resolve(cache, 'spec', base + '.json'), 'utf8')),
      }
    }
    return { id: key, value: data[method] ?? {} }
  })
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url())
    if (url.origin !== origin) return route.abort()
    const name = url.pathname.slice(1)
    const contentType = name.endsWith('.html')
      ? 'text/html; charset=utf-8'
      : name.endsWith('.css')
        ? 'text/css'
        : name.endsWith('.png')
          ? 'image/png'
          : 'text/javascript'
    const body =
      name === 'parent.html'
        ? '<iframe src="index.html" style="width:1000px;height:660px" sandbox="allow-scripts allow-downloads allow-modals allow-forms"></iframe>'
        : await asset(name)
    return route.fulfill({ body, contentType })
  })
  let frame
  const el = (selector) => frame.locator(selector)
  async function open(mode) {
    data.getDevList.legacyEditor = mode !== 'full'
    data.getDevList.catalogOnly = mode === 'catalog'
    await page.goto(origin + '/parent.html?' + mode)
    await page.evaluate(() => {
      const { port1, port2 } = new MessageChannel()
      port1.onmessage = async ({ data }) => {
        if (data.kind === 'request') port1.postMessage(await window.reply(data))
      }
      document.querySelector('iframe').contentWindow.postMessage('sage:editor', '*', [port2])
    })
    frame = page.frames().find((f) => f.url().endsWith('index.html'))
    await el('.rule-list-item-left-title').first().waitFor()
  }
  try {
    await open('full')
    await el('.rule-list-item-left-title').first().click()
    await el('.sage-load-error').waitFor()
    assert.equal(await el('.panel-empty,.graph-toolbar-action-save-btn').count(), 0)
    await page.keyboard.press('Control+s')
    assert.equal(calls.includes('setGraph'), false)
    await el('.sage-load-error button').click()
    await el('.card-wrapper').first().waitFor()
    assert.equal(calls.filter((x) => x === 'getGraph').length, 2)
    console.log('Failed read → retry → loaded card')
    const name = el('.graph-toolbar-name')
    await name.fill('New name')
    const dirty = el('.app-header-menu-item-selected label span')
    await dirty.waitFor()
    const save = el('.graph-toolbar-action-save-btn')
    await save.click()
    await frame.waitForFunction(() => !document.querySelector('.ant-spin-spinning'))
    await el('.app-header-menu-item-selected .app-header-menu-item-action').click()
    const modal = el('.ant-modal-confirm')
    await modal.waitFor()
    await modal.locator('button').first().click()
    await modal.waitFor({ state: 'hidden' })
    assert.equal(await name.inputValue(), 'New name')
    assert.equal(calls.filter((x) => x === 'setGraph').length, 1)
    assert.equal(calls.includes('deleteVar'), false)
    failSave = false
    await save.click()
    await dirty.waitFor({ state: 'detached' })
    assert.equal(calls.filter((x) => x === 'setGraph').length, 2)
    assert.equal(writes.at(-1).nodes.find((node) => node.id === 'distant').cfg.name, '走廊延时')
    assert.equal(calls.filter((x) => x === 'deleteVar').length, 1)
    assert.ok(calls.indexOf('deleteVar') > calls.lastIndexOf('setGraph'))
    console.log('Save conflict → retained draft → successful save')
    blockSave = {
      arrived: Promise.withResolvers(),
      release: Promise.withResolvers(),
    }
    await name.fill('Pending name')
    await save.click()
    await Promise.race([blockSave.arrived.promise, page.waitForTimeout(1500)])
    await save.click()
    await name.fill('Later name')
    blockSave.release.resolve()
    blockSave = null
    await frame.waitForFunction(() => !document.querySelector('.ant-spin-spinning'))
    assert.equal(await dirty.count(), 1)
    assert.equal(writes.length, 2)
    assert.equal(writes.at(-1).cfg.userData.name, 'Pending name')
    await save.click()
    await dirty.waitFor({ state: 'detached' })
    assert.equal(writes.at(-1).cfg.userData.name, 'Later name')
    console.log('Repeated save coalesced and edit during write preserved')
    await el('.graph-toolbar-action-item').last().click()
    await el('.sage-log-error').waitFor()
    assert.equal(calls.filter((x) => x === 'getLog').length, 2)
    assert.equal(await frame.getByText('获取日志成功').count(), 0)
    failPage = false
    await el('.sage-log-error button').click()
    await el('.panel-log-header').filter({ hasText: /\d\d:\d\d:\d\d/ }).waitFor()
    assert.equal(await el('.sage-log-error').count(), 0)
    assert.equal(calls.filter((x) => x === 'getLog').length, 4)
    assert.deepEqual(errors, [])
    console.log('Incomplete logs → retry from first page')
    await checkLayout(frame)
    logTimes = [5000]
    await el('.graph-toolbar-action-item').last().click()
    await el('.panel-log-header').filter({ hasText: /\d\d:\d\d:\d\d/ }).waitFor()
    assert.match(await el('.panel-log-header').innerText(), /\d\d:\d\d:\d\d/)
    assert.deepEqual(errors, [])
    console.log('One log frame')

    data.getBackupList = [
      {
        fileName: 'test.bak',
        ts: Date.now(),
        did: 'placeholder',
        deviceName: 'Example',
      },
    ]
    data.getVarList = {
      sample: { type: 'number', value: 5, userData: { name: 'Counter' } },
    }
    data.getVarValue = { value: 5 }
    await open('legacy')
    await el('.rule-list-item-right-more').hover()
    const item = (text) => frame.getByRole('menuitem', { name: text })
    await item('添加标签').waitFor()
    assert.equal(await item('添加标签').isDisabled(), true)
    assert.equal(await item('重命名').isDisabled(), false)
    await frame.getByText('恢复与备份', { exact: true }).hover()
    await item('备份至云端').waitFor()
    for (const text of ['备份至云端', '恢复备份', '自动备份设置'])
      assert.equal(await item(text).isDisabled(), true, text)
    assert.equal(await item('备份至本地').isDisabled(), false)
    await item('云端备份文件列表').click()
    const list = el('.backup-cloud-list-modal')
    await list.getByText('test.bak').waitFor()
    for (const text of ['恢复', '删除', '导出'])
      assert.equal(await list.getByRole('button', { name: text }).isDisabled(), true, text)
    await list.locator('.ant-modal-close').click()
    await list.waitFor({ state: 'hidden' })
    await frame.getByText('全局变量列表', { exact: true }).click()
    await el('.var-action .icon-square').first().hover()
    await item('编辑').click()
    const edit = el('.ant-modal:visible')
    assert.equal(await edit.getByPlaceholder('请输入变量名称').isDisabled(), true)
    await edit.getByPlaceholder('请输入新的值').fill('6')
    await edit.locator('.ant-btn-primary').click()
    await edit.waitFor({ state: 'hidden' })
    assert.equal(calls.filter((x) => x === 'setVarValue').length, 1)
    assert.equal(calls.includes('setVarConfig'), false)
    console.log('Legacy variable value only, backup list and local export')
    await frame.getByText('自动化列表', { exact: true }).click()
    await el('.rule-list-item-right-more').hover()
    await item('创建副本').click()
    const legacySave = el('.graph-toolbar-action-save-btn')
    const legacyDirty = el('.app-header-menu-item-selected label span')
    await legacyDirty.waitFor()
    await legacySave.click()
    await legacyDirty.waitFor({ state: 'detached' })
    assert.equal(writes.at(-1).create, true)
    assert.deepEqual(writes.at(-1).cfg.userData.tags, [])
    await el('.app-header-menu-item-selected .app-header-menu-item-action').click()
    await frame.getByText('Example-副本', { exact: true }).click()
    await el('.graph-toolbar-name').fill('Reopened')
    await legacyDirty.waitFor()
    await legacySave.click()
    await legacyDirty.waitFor({ state: 'detached' })
    assert.equal(writes.filter((x) => x.create).length, 1)
    assert.equal(writes.at(-1).id, copyId)
    assert.equal(writes.at(-1).cfg.id, copyId)
    logId = copyId
    failPage = true
    await el('.graph-toolbar-action-item').last().click()
    await el('.sage-log-error').waitFor()
    assert.match(await el('.sage-log-error').innerText(), /升级家庭服务/)
    failPage = false
    await el('.sage-log-error button').click()
    await el('.panel-log-header').filter({ hasText: /\d\d:\d\d:\d\d/ }).waitFor()
    assert.match(await el('.panel-log-header').innerText(), /\d\d:\d\d:\d\d/)
    console.log('Legacy tagged copy → close → edit assigned ID → replay its log')
    data.getGraphList = [cfg]

    await open('catalog')
    assert.equal(await el('.rule-list-item-right-switch').isDisabled(), true)
    assert.equal(await frame.getByRole('button', { name: '创建自动化' }).isDisabled(), true)
    await el('.rule-list-item-left-title').first().click()
    const catalogSave = el('.graph-toolbar-action-save-btn')
    await catalogSave.waitFor()
    assert.equal(await catalogSave.isDisabled(), true)
    const before = writes.length
    await page.keyboard.press('Control+s')
    assert.equal(writes.length, before)
    assert.deepEqual(errors, [])
    console.log('Catalog service read-only controls')
  } catch (e) {
    console.error(errors, calls, (await el('body').innerText()).slice(0, 330))
    throw e
  }
} finally {
  await browser.close()
}
