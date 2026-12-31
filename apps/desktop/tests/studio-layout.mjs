import assert from 'node:assert/strict'

// Runs inside the pinned editor fixture in studio-failures.mjs.
export async function checkLayout(frame) {
  const iframe = await frame.frameElement()
  const el = (selector) => frame.locator(selector)
  const forward = el('.panel-log-header-go-right').first()
  await forward.waitFor()
  for (const width of [320, 620, 621, 722, 980, 981, 988]) {
    await iframe.evaluate((node, size) => (node.style.width = size + 'px'), width)
    await frame.waitForFunction((size) => innerWidth === size, width)
    const clipped = await frame.evaluate(() => {
      const items = document.querySelectorAll(
        '.panel-log-header-left > *, .graph-toolbar-action > *, .graph-toolbar-name',
      )
      return [...items]
        .filter((item) => {
          const b = item.getBoundingClientRect()
          return b.left < 0 || b.right > innerWidth || b.bottom > innerHeight
        })
        .map((item) => item.className)
    })
    assert.deepEqual(clipped, [], 'Cropped controls at ' + width + 'px')
  }
  await forward.click()
  await el('.panel-log-header-go-left:not(.disabled)').first().waitFor()
  console.log('Log step controls in bounds at 320–988px')

  await el('.graph-toolbar-action-item').last().click()
  await el('.panel-log-header').waitFor({ state: 'detached' })
  await el('.graph-toolbar-action-scale').hover()
  await frame.getByText('适应内容', { exact: true }).click()
  await frame.waitForFunction(
    () => parseInt(document.querySelector('.graph-toolbar-action-scale').textContent) < 10,
  )
  await el('.sage-find').click()
  const search = el('.sage-finder input')
  await search.fill('找不到')
  await el('.sage-finder p').waitFor()
  await search.fill('走廊延时')
  assert.equal(await el('.sage-results button:visible').count(), 1)
  assert.match(await el('.sage-results button:visible').innerText(), /1 分钟/)
  await search.fill('延时')
  assert.equal(await el('.sage-results button:visible').count(), 2)
  await search.press('ArrowDown')
  await frame.page().keyboard.press('ArrowDown')
  await frame.page().keyboard.press('Enter')
  await el('.sage-finder').waitFor({ state: 'detached' })
  await frame.waitForFunction(() => document.querySelector('.graph-toolbar-action-scale').innerText === '100%')
  const target = el('.card-wrapper[data-id="distant"]')
  await target.waitFor()
  assert.ok(
    await target.evaluate((card) => {
      const b = card.getBoundingClientRect()
      const panel = card.closest('.panel').getBoundingClientRect()
      return Math.abs((b.left + b.right - panel.left - panel.right) / 2) < 2
    }),
  )
  assert.equal(await el('.app-header-menu-item-selected label span').count(), 0)
  console.log('Full graph → keyboard search → distant card centered at 100%')
}
