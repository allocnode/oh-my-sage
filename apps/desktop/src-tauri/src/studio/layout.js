// The editor only mounts cards within the viewport. Search its active graph,
// then use its own navigation tool, including for cards far outside the view.
window.sageReading = (editor, models, describe) => {
  window.sageFindCards = () => {
    const id = editor.graphTool.id
    const devices = new Map(editor.gateway.data.devList.map((d) => [d.did, d]))
    const saved = window.sageSavedLabels(id)
    const panel = document.createElement('dialog')
    panel.className = 'sage-finder'
    panel.setAttribute('aria-label', '找卡片')
    const search = document.createElement('input')
    search.type = 'search'
    search.autofocus = true
    search.placeholder = '输入设备、房间或卡片名称'
    search.setAttribute('aria-label', search.placeholder)
    const done = document.createElement('button')
    done.textContent = '关闭'
    done.onclick = () => panel.close()
    const list = document.createElement('div')
    list.className = 'sage-results'
    const empty = document.createElement('p')
    empty.textContent = editor.data.length ? '没有匹配的卡片' : '当前画布还没有卡片'
    const entries = editor.data.map((card, i) => {
      const device = devices.get(card.props?.did)
      const details = [models[card.type]?.label, device?.roomName, device?.name]
      const old = saved.get(card.id)
      const label = card.cfg?.name === card.type && old?.type === card.type ? old.label : card.cfg?.name
      if (label && label !== card.type && label !== card.id) details.push(label)
      const ms = card.props?.timeout
      if (card.type === 'delay' && Number.isFinite(ms) && ms > 0)
        details.push(ms % 60000 === 0 ? ms / 60000 + ' 分钟' : ms / 1000 + ' 秒')
      if (device && card.props.siid) details.push(describe(card))
      const row = document.createElement('button')
      const name = [...new Set(details.filter(Boolean))].join(' · ') || '卡片'
      row.textContent = `${i + 1}. ${name}`
      row.onclick = () => {
        panel.close()
        if (editor.graphTool.id === id && editor.data.some((n) => n.id === card.id))
          editor.transformTool.moveElementToCenter(card.id)
      }
      list.append(row)
      return row
    })
    const filter = () => {
      const query = search.value.trim().toLowerCase()
      for (const row of entries) row.hidden = !row.textContent.toLowerCase().includes(query)
      empty.hidden = entries.some((row) => !row.hidden)
      list.scrollTop = 0
    }
    search.oninput = filter
    panel.onkeydown = (event) => {
      event.stopPropagation()
      if (event.isComposing) return
      if (event.key === 'Escape') {
        event.preventDefault()
        return panel.close()
      }
      const visible = entries.filter((row) => !row.hidden)
      if (event.key === 'Enter' && event.target === search) {
        event.preventDefault()
        return visible[0]?.click()
      }
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
      event.preventDefault()
      const next = visible.indexOf(event.target) + (event.key === 'ArrowDown' ? 1 : -1)
      if (next < 0) search.focus()
      else visible[next]?.focus()
    }
    panel.onclose = () => panel.remove()
    panel.onclick = (event) => {
      if (event.target === panel) panel.close()
    }
    panel.append(search, done, list, empty)
    filter()
    document.body.append(panel)
    panel.showModal()
  }
}
