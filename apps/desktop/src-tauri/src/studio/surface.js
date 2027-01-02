// The sandbox has no Tauri permissions, cookies or account storage.
// Only its parent window owns the authenticated connection.
;(() => {
  let active = null
  let next = 0
  const waiting = new Map()
  const storage = new Map()
  const preferences = new Set(['setting-mode', 'setting-color', 'setting-arrow', 'setting-line'])
  const initial = new URLSearchParams(location.hash.substring(1))
  for (const key of preferences) {
    const value = initial.get(key)
    if (value && /^[0-9]$/.test(value)) storage.set(key, value)
  }
  const memory = {
    get length() {
      return storage.size
    },
    getItem(key) {
      return storage.get(key) ?? null
    },
    setItem(key, value) {
      storage.set(key, String(value))
      if (preferences.has(key)) active?.postMessage({ kind: 'setting', key, value: String(value) })
    },
    removeItem(key) {
      storage.delete(key)
    },
    key(index) {
      return [...storage.keys()][index] ?? null
    },
    clear() {
      storage.clear()
    },
  }
  Object.defineProperty(window, 'localStorage', { value: memory })
  const channel = new Promise((resolve) => {
    const receive = (event) => {
      if (event.source !== parent || event.data !== 'sage:editor' || event.ports.length !== 1) return
      window.removeEventListener('message', receive)
      active = event.ports[0]
      let inserting = false
      active.onmessage = async ({ data }) => {
        if (data?.kind === 'insert') {
          if (inserting) return
          inserting = true
          let ok = false
          try {
            ok = !directoryOnly && (await insertCard?.(data)) === true
          } catch {
            ok = false
          }
          inserting = false
          active.postMessage({ kind: 'inserted', ok })
          return
        }
        if (data?.kind === 'preview') {
          let graph
          try {
            graph = JSON.parse(JSON.stringify(current?.()))
          } catch {
            graph = null
          }
          active.postMessage({
            kind: 'graph',
            original: toService(originals.get(graph?.id)),
            value: toService(graph),
          })
          return
        }
        const task = waiting.get(data?.id)
        if (!task) return
        waiting.delete(data.id)
        clearTimeout(task.timer)
        if (data.error) task.reject(new Error(data.error))
        else task.resolve(data.value)
      }
      resolve(active)
    }
    window.addEventListener('message', receive)
  })
  let current, measure, insertCard
  async function request(method, params) {
    const port = await channel
    const id = ++next
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        waiting.delete(id)
        if (method === 'setGraph') {
          notice('blocked')
          reject(new Error('write_unknown'))
        } else reject(new Error('编辑器等待中枢响应超时'))
      }, 130000)
      waiting.set(id, { resolve, reject, timer })
      port.postMessage({
        kind: 'request',
        id,
        method,
        params: JSON.parse(JSON.stringify(params ?? {})),
      })
    })
  }
  // The vendor model parser needs public translations and model definitions.
  // Only those specific requests are resolved by the host's local cache.
  window.sageAppearance = () => active?.postMessage({ kind: 'appearance' })
  const notice = (action) => active?.postMessage({ kind: 'update', action })
  window.sageUnsupported = () => notice(directoryOnly ? 'read-only' : 'legacy')
  window.open = (link) => {
    request('help', { link: String(link) }).catch(() => notice('help'))
    return null
  }
  window.addEventListener(
    'click',
    (event) => {
      const link = event.target?.closest?.('a.card-head-extra-link[target="_blank"]')
      if (!link) return
      event.preventDefault()
      window.open(link.href)
    },
    true,
  )
  const localFetch = window.fetch?.bind(window)
  window.fetch = async function (input) {
    const u = new URL(typeof input === 'string' ? input : input.url, location.href)
    if (u.protocol === 'data:' || u.protocol === 'blob:') return localFetch(input)
    if (u.origin !== 'https://miot-spec.org') return new Response(null, { status: 403 })
    const data = await request('spec', {
      path: u.pathname,
      urn: u.searchParams.get('type') ?? u.searchParams.get('urn') ?? '',
    })
    return Response.json(data)
  }
  // The hub stores pan and zoom in the rule. Only adapt an untouched
  // origin. An explicit pan/zoom still uses the editor's own setter.
  let layoutFrame
  window.sageLayout = (apply) => {
    cancelAnimationFrame(layoutFrame)
    layoutFrame = requestAnimationFrame(() => apply())
  }
  const views = new WeakMap()
  const edited = new WeakSet()
  window.sageViewport = (raw, size, nodes) => {
    if (
      !raw ||
      typeof raw !== 'object' ||
      edited.has(raw) ||
      !nodes?.length ||
      raw.x ||
      raw.y ||
      (raw.scale && raw.scale !== 1) ||
      raw.rotate
    )
      return raw
    const { width, height } = size
    if (!(width > 100 && height > 100)) return raw
    const previous = views.get(raw)
    if (previous?.width === width && previous.height === height) return previous.view
    const positions = [],
      notes = []
    for (const n of nodes) {
      const p = n.cfg?.pos
      if (p && [p.x, p.y, p.width, p.height].every(Number.isFinite) && p.width > 0 && p.height > 0) {
        ;(n.type === 'nop' ? notes : positions).push(p)
      }
    }
    if (!positions.length) return raw
    let x0 = Math.min(...positions.map((p) => p.x)),
      y0 = Math.min(...positions.map((p) => p.y))
    let x1 = Math.max(...positions.map((p) => p.x + p.width)),
      y1 = Math.max(...positions.map((p) => p.y + p.height))
    const edge = 22
    if (x0 >= 0 && y0 >= 0 && x1 <= width && y1 <= height) {
      views.set(raw, { width, height, view: raw })
      return raw
    }
    const fit = () => Math.min(1, (width - 2 * edge) / (x1 - x0), (height - 2 * edge) / (y1 - y0))
    if (fit() >= 0.6) {
      // Include distant notes when doing so does not make the action chain
      // significantly smaller. Keep every card at its stored coordinates.
      const before = [x0, y0, x1, y1],
        flowScale = fit()
      for (const p of notes) {
        x0 = Math.min(x0, p.x)
        y0 = Math.min(y0, p.y)
        x1 = Math.max(x1, p.x + p.width)
        y1 = Math.max(y1, p.y + p.height)
      }
      if (fit() < Math.max(0.6, flowScale * 0.9)) [x0, y0, x1, y1] = before
    } else {
      // On very large graphs keep the entry cards readable. The native
      // “fit content” control always includes every card and note.
      const first = positions.filter((p) => p.x <= x0 + 8).sort((a, b) => a.y - b.y)[0]
      x1 = first.x + first.width
      y0 = first.y
      y1 = y0 + first.height
      for (const p of positions.sort((a, b) => a.x - b.x || a.y - b.y)) {
        const right = Math.max(x1, p.x + p.width),
          top = Math.min(y0, p.y),
          bottom = Math.max(y1, p.y + p.height)
        if ((right - x0) * 0.7 <= width - 2 * edge && (bottom - top) * 0.7 <= height - 2 * edge) {
          x1 = right
          y0 = top
          y1 = bottom
        }
      }
    }
    const scale = fit()
    // Keep any axis which already fits at the stored zoom. A card above
    // the origin should not move the whole graph sideways.
    const offset = (min, max, space) => {
      if (scale === 1 && min >= 0 && max <= space) return 0
      return (space - (min + max) * scale) / 2
    }
    const display = {
      x: offset(x0, x1, width),
      y: offset(y0, y1, height),
      scale,
    }
    // A distant note above the chain can leave a thin, unreadable strip.
    // Use the spare margin to bring its edge just outside the viewport.
    for (const p of notes) {
      const bottom = (p.y + p.height) * scale + display.y
      if (
        p.y + p.height <= y0 &&
        p.y * scale + display.y < 0 &&
        bottom > 0 &&
        bottom + edge <= y0 * scale + display.y
      )
        display.y -= bottom + 1
    }
    const view = { ...raw }
    for (const key of Object.keys(display))
      Object.defineProperty(view, key, {
        enumerable: true,
        configurable: true,
        get() {
          return edited.has(raw) ? raw[key] : display[key]
        },
        set(value) {
          if (!edited.has(raw)) {
            Object.assign(raw, display)
            edited.add(raw)
            views.delete(raw)
          }
          raw[key] = value
        },
      })
    views.set(raw, { width, height, view })
    return view
  }
  // The hub can return products before a matching public specification
  // exists. Keep the device in the list even if the card picker cannot
  // resolve its actions. V3 has no family at the V2 URN position.
  window.sageDeviceType = (dictionary, row) => {
    if (!row.sageDetailNotice) {
      const type = dictionary.getDeviceType(row.urn)
      if (type.deviceTypeDescription && type.deviceTypeDescription !== type.deviceType) return type
    }
    const label = row.sageCategory || '其他设备'
    return { deviceType: 'catalog:' + label, deviceTypeDescription: label }
  }
  // The details dialog is keyed by physical device and specification.
  // Keep a cached answer for this device on a failed refresh.
  window.sageDetailFailed = (current) =>
    current.sageNotice ? { sageNotice: '暂时没读到这台设备的功能。', sageRetry: true } : current
  const placeholders = new Map()
  // The same image widget is used in the library, detail, picker and graph.
  // It preloads off-DOM and can replace an image after the DOM error handler.
  window.sageDeviceImages = (images, react) => ({
    Z(props) {
      const fallback = props.src && placeholders.get(new URL(props.src, location.href).href)
      return react.createElement(images.Z, fallback ? { ...props, fallback } : props)
    },
  })
  window.addEventListener(
    'error',
    (event) => {
      const img = event.target
      if (img instanceof HTMLImageElement) {
        const fallback = placeholders.get(img.src)
        if (fallback && fallback !== img.src) {
          // The stock image component otherwise replaces our next source with
          // a successfully loaded 1 × 1 transparent GIF in the same event.
          event.stopImmediatePropagation()
          img.src = fallback
        }
      }
    },
    true,
  )
  const listed = new Map()
  const loaded = new Map()
  const local = new Map()
  const originals = new Map()
  // The gateway overwrites cfg.name with the card type when normalizing
  // some older drawings. Keep their human labels searchable as well.
  window.sageSavedLabels = (id) =>
    new Map((originals.get(id)?.nodes ?? []).map((n) => [n.id, { type: n.type, label: n.cfg?.name }]))
  // Use the editor's own file parser. It emits delete-all calls before it has
  // even visited the incoming cards. Collect its intent, apply replacements
  // first, and only then remove objects missing from the incoming backup.
  let collecting = null
  let legacy = false
  let directoryOnly = false
  // Older services allocate a different ID on creation. The editor keeps the
  // tab, undo history and cached variables keyed by its original draft ID.
  const assigned = new Map()
  const drafts = new Map()
  const stale = new Set()
  const creating = new Set()
  window.sageGraphId = (id) => assigned.get(id) ?? id
  function scopeId(scope, ids) {
    if (typeof scope !== 'string' || !scope.startsWith('R')) return scope
    const id = ids.get(scope.slice(1))
    return id ? 'R' + id : scope
  }
  function bindScopes(value, ids) {
    if (!value || typeof value !== 'object') return
    for (const key of Object.keys(value)) {
      if (key === 'scope') value[key] = scopeId(value[key], ids)
      else bindScopes(value[key], ids)
    }
  }
  function translateGraph(graph, ids) {
    if (!graph || !ids.size) return graph
    const result = structuredClone(graph)
    if (ids.has(result.id)) result.id = ids.get(result.id)
    if (ids.has(result.cfg?.id)) result.cfg.id = ids.get(result.cfg.id)
    for (const node of result.nodes ?? []) bindScopes(node.props, ids)
    for (const variable of result.variables ?? []) variable.scope = scopeId(variable.scope, ids)
    return result
  }
  const toService = (graph) => translateGraph(graph, assigned)
  const variablesById = (rows) =>
    Array.isArray(rows) ? Object.fromEntries(rows.map((row) => [row.id, row])) : rows
  async function archiveRead(method, params) {
    if (directoryOnly) {
      active.postMessage({ kind: 'update', action: 'export' })
      throw new Error('当前服务未提供完整的备份数据')
    }
    const result = await request(method, params)
    if (method === 'getVarScopeList' && Array.isArray(result)) return { scopes: result }
    return method === 'getVarList' ? variablesById(result) : result
  }
  async function restore(parse) {
    if (legacy) {
      active.postMessage({ kind: 'update' })
      throw new Error('家庭服务需要更新')
    }
    const batch = {
      remove: new Set(),
      scopes: new Set(),
      rules: new Map(),
      variables: new Map(),
    }
    const bucket = (scope) => {
      if (!batch.variables.has(scope)) batch.variables.set(scope, new Map())
      return batch.variables.get(scope)
    }
    collecting = (method, p) => {
      switch (method) {
        case 'deleteGraph':
          batch.remove.add(p.id)
          break
        case 'deleteVar':
          batch.scopes.add(p.scope)
          break
        case 'createVar':
          bucket(p.scope).set(p.id, { ...p })
          break
        case 'setVarValue': {
          const item = bucket(p.scope).get(p.id)
          if (item) item.value = p.value
          break
        }
        case 'setGraph':
          batch.rules.set(p.id, p)
          break
      }
      return {}
    }
    try {
      await parse()
    } finally {
      collecting = null
    }
    const obsolete = []
    for (const [id, rule] of batch.rules) {
      if (!id || rule.cfg?.id !== id || !Array.isArray(rule.nodes)) throw new Error('备份中的自动化不完整')
      if (batch.remove.delete(id)) await callAPI('getGraph', { id })
    }
    const scopes = new Set([...batch.scopes, ...batch.variables.keys()])
    const existing = new Map()
    for (const scope of scopes) {
      const rows = batch.scopes.has(scope) ? variablesById(await request('getVarList', { scope })) : {}
      existing.set(scope, rows)
      for (const [id, old] of Object.entries(rows)) {
        const incoming = bucket(scope).get(id)
        if (!incoming && !(scope.startsWith('R') && batch.remove.has(scope.slice(1))))
          obsolete.push({ scope, id })
        else if (incoming && incoming.type !== old.type) throw new Error('同名变量的类型不同，无法恢复')
      }
    }
    for (const [scope, rows] of batch.variables) {
      for (const [id, item] of rows) {
        const old = existing.get(scope)?.[id]
        if (!old) await callAPI('createVar', item)
        else {
          if (item.userData?.name && old.userData?.name !== item.userData.name)
            await callAPI('setVarConfig', {
              scope,
              id,
              userData: item.userData,
            })
          if (item.value !== undefined && item.value !== old.value)
            await callAPI('setVarValue', { scope, id, value: item.value })
        }
      }
    }
    for (const rule of batch.rules.values()) await callAPI('setGraph', rule)
    for (const id of batch.remove) await callAPI('deleteGraph', { id })
    for (const item of obsolete) await request('deleteVar', item)
    clearDrawings()
  }
  function clearDrawings() {
    assigned.clear()
    drafts.clear()
    stale.clear()
    listed.clear()
    loaded.clear()
    originals.clear()
    local.clear()
  }

  function remember(id, revision) {
    if (
      typeof revision?.baseHash === 'string' &&
      revision.baseHash &&
      typeof revision.baseLayoutHash === 'string' &&
      revision.baseLayoutHash
    ) {
      loaded.set(id, {
        baseHash: revision.baseHash,
        baseLayoutHash: revision.baseLayoutHash,
      })
      stale.delete(id)
    }
  }
  async function callAPI(method, params = {}) {
    if (collecting && ['deleteGraph', 'deleteVar', 'createVar', 'setVarValue', 'setGraph'].includes(method))
      return collecting(method, params)
    if (method === 'getDevList') {
      const result = await request(method, params)
      legacy = result.legacyEditor === true
      directoryOnly = result.catalogOnly === true
      window.sageLegacy = legacy
      window.sageCatalogOnly = directoryOnly
      placeholders.clear()
      for (const entry of Object.values(result.devList)) {
        // Directory membership is enough to label existing cards, but is
        // independent of the hub's permission to offer a new device action.
        // The original editor drops a whole device if any of these legacy
        // fields is missing. Adapt at its boundary so an unreported online
        // flag stays unknown in the rest of the app.
        for (const key of ['urn', 'model', 'modelName', 'roomName', 'name'])
          if (typeof entry[key] !== 'string') entry[key] = ''
        entry.roomId = String(entry.roomId ?? entry.roomName)
        for (const key of ['online', 'specV2Access', 'pushAvailable', 'specV3Access'])
          entry[key] = entry[key] === true
        if (result.catalogOnly) entry.sageCatalog = true
        const v3 = entry.urn.startsWith('urn:aiot-spec-v3:') || (entry.specV3Access && !entry.specV2Access)
        if (v3) {
          entry.sageDetailNotice = '这台设备使用新版协议，当前极客版还不能为它添加卡片。'
        } else if (!/^urn:miot-spec-v2:device:[^:]+:/.test(entry.urn)) {
          entry.sageDetailNotice = '中枢还没提供这台设备的功能清单。请稍后刷新设备列表。'
        }
        if (entry.placeholder && entry.icon) {
          const key = new URL(entry.icon, location.href).href
          if (
            entry.icon.startsWith('./product/') &&
            /^[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)+$/.test(entry.model)
          ) {
            const catalog = new URL('./catalog/' + entry.model, location.href).href
            placeholders.set(key, catalog)
            placeholders.set(catalog, entry.placeholder)
          } else placeholders.set(key, entry.placeholder)
        }
        delete entry.placeholder
      }
      return result
    }
    if (method === 'getVarScopeList') {
      if (directoryOnly)
        return {
          scopes: ['global', ...Array.from(listed.keys(), (id) => 'R' + id)],
        }
      const data = await request(method, params)
      const result = Array.isArray(data) ? { scopes: data } : data
      if (drafts.size && Array.isArray(result.scopes))
        result.scopes = result.scopes.map((scope) => scopeId(scope, drafts))
      return result
    }
    if (method === 'getGraphList') {
      const rows = await request(method, params)
      listed.clear()
      for (const c of rows) {
        if (drafts.has(c.id)) c.id = drafts.get(c.id)
        const saved = originals.get(c.id)?.cfg
        if (c.userData?.lastUpdateTime == null && saved?.userData)
          c.userData = { ...saved.userData, ...c.userData }
        listed.set(c.id, c.userData?.lastUpdateTime)
      }
      return rows
    }
    if (method === 'getGraph') {
      const row = translateGraph(await request(method, toService(params)), drafts)
      measure?.(row.nodes)
      remember(params.id, row.revision)
      originals.set(params.id, structuredClone({ id: params.id, cfg: row.cfg, nodes: row.nodes }))
      return row
    }
    // A new drawing can declare local variables before its graph exists.
    // Send them together with the graph to the existing commit coordinator.
    const scope = params.scope
    // The gateway UI sends this in parallel with deleteGraph. The service
    // already removes its local variables as part of that exact operation.
    if (method === 'deleteVar' && params.all && /^R.+/.test(scope)) {
      local.delete(scope)
      return {}
    }
    if (
      typeof scope === 'string' &&
      /^R\d{13}$/.test(scope) &&
      !listed.has(scope.slice(1)) &&
      !assigned.has(scope.slice(1)) &&
      !loaded.has(scope.slice(1))
    ) {
      if (!local.has(scope)) local.set(scope, new Map())
      const vars = local.get(scope)
      if (method === 'createVar') {
        vars.set(params.id, { ...params })
        return {}
      }
      if (method === 'getVarList') return Object.fromEntries(vars)
      if (method === 'deleteVar') {
        vars.delete(params.id)
        return {}
      }
      const v = vars.get(params.id)
      if (v) {
        if (method === 'setVarValue' || method === 'setVarConfig') {
          Object.assign(v, params)
          return {}
        }
        if (method === 'getVarConfig') return v
        if (method === 'getVarValue') return { value: v.value }
      }
    }
    if (['setGraph', 'changeGraphConfig', 'deleteGraph'].includes(method)) {
      const id = params.id
      if (stale.has(id) || creating.has(id)) {
        notice(assigned.has(id) ? 'saved-reload' : 'blocked')
        throw new Error('请先核对自动化列表')
      }
      if (!loaded.has(id) && (method !== 'setGraph' || listed.has(id))) {
        const snapshot = await callAPI('getGraph', { id })
        const seen = listed.get(id)
        if (!loaded.has(id) || (seen != null && snapshot.cfg?.userData?.lastUpdateTime !== seen)) {
          loaded.delete(id)
          active.postMessage({ kind: 'conflict' })
          throw new Error('自动化已变化，请重新打开')
        }
      }
      const payload = { id, base: loaded.get(id) }
      if (method === 'changeGraphConfig') payload.cfg = params
      if (method === 'setGraph') {
        payload.cfg = params.cfg
        payload.nodes = params.nodes
        if (originals.has(id) && Array.isArray(payload.nodes)) {
          const saved = window.sageSavedLabels(id)
          payload.nodes = payload.nodes.map((node) => {
            const old = saved.get(node.id)
            if (!old?.label || old.type !== node.type || node.cfg?.name !== node.type) return node
            return { ...node, cfg: { ...node.cfg, name: old.label } }
          })
        }
        const declarations = local.get('R' + id)
        if (declarations)
          payload.variables = [...declarations.values()].map(({ scope, id, type, value, userData }) => ({
            scope,
            id,
            type,
            value,
            name: userData?.name,
          }))
      }
      const create =
        legacy &&
        !directoryOnly &&
        method === 'setGraph' &&
        !loaded.has(id) &&
        !listed.has(id) &&
        !assigned.has(id)
      const copiedTags = create && payload.cfg?.userData?.tags?.length
      if (copiedTags || (assigned.has(id) && payload.cfg?.userData?.tags?.length)) {
        payload.cfg = {
          ...payload.cfg,
          userData: { ...payload.cfg.userData, tags: [] },
        }
      }
      if (create) {
        payload.create = true
        creating.add(id)
      }
      let value
      try {
        value = await request(method, toService(payload))
        if (create) {
          if (!value?.graphId) throw new Error('write_unknown')
          assigned.set(id, value.graphId)
          drafts.set(value.graphId, id)
          if (copiedTags) notice('copy-tags')
          if (value.refreshRequired || !value.baseHash || !value.baseLayoutHash) {
            stale.add(id)
            notice('saved-reload')
          }
        }
      } catch (error) {
        if (create && error.message === 'write_unknown') stale.add(id)
        throw error
      } finally {
        if (create) creating.delete(id)
      }
      if (method === 'deleteGraph') {
        drafts.delete(assigned.get(id))
        assigned.delete(id)
        loaded.delete(id)
        originals.delete(id)
        listed.delete(id)
      } else {
        remember(id, value)
        const previous = originals.get(id)
        const nodes = payload.nodes ?? previous?.nodes
        if (nodes) originals.set(id, JSON.parse(JSON.stringify({ id, cfg: payload.cfg, nodes })))
        listed.set(id, payload.cfg?.userData?.lastUpdateTime)
      }
      local.delete('R' + id)
      return value
    }
    const value = await request(method, scope ? { ...params, scope: scopeId(scope, assigned) } : params)
    if (drafts.size && method === 'getVarList')
      for (const variable of Object.values(value)) {
        if (variable?.scope) variable.scope = scopeId(variable.scope, drafts)
      }
    if (method === 'getVarConfig' && value?.scope) value.scope = scopeId(value.scope, drafts)
    if (method === 'getVarList') return variablesById(value)
    if (method === 'loadBackup') clearDrawings()
    return value
  }
  window.mountSageEditor = async function (editor) {
    const port = await channel
    try {
      insertCard = editor.insert
      current = editor.current
      measure = editor.measure
      await editor.start({ callAPI }, restore, archiveRead)
      let opened = false
      let canvasId = ''
      let overview = false
      const observe = () => {
        const open = !!document.querySelector('.graph-toolbar')
        const percent = open
          ? parseInt(document.querySelector('.graph-toolbar-action-scale')?.textContent || '')
          : 100
        if (overview !== percent < 80) {
          overview = percent < 80
          document.documentElement.classList.toggle('sage-overview', overview)
        }
        const graph = open ? (window.sageGraphId(current?.()?.id) ?? '') : ''
        if (open !== opened || graph !== canvasId) {
          canvasId = graph
          opened = open
          port.postMessage({
            kind: 'canvas',
            open,
            ...(graph ? { graph } : {}),
          })
        }
      }
      let pending = false
      const observer = new MutationObserver(() => {
        if (pending) return
        pending = true
        requestAnimationFrame(() => {
          pending = false
          observe()
        })
      })
      observer.observe(document.querySelector('#app'), {
        childList: true,
        subtree: true,
        characterData: true,
      })
      observe()
      window.addEventListener('keydown', (e) => {
        if (
          e.key === 'Escape' &&
          !e.defaultPrevented &&
          !document.querySelector(
            '.ant-modal-wrap:not([style*="display: none"]),.ant-dropdown:not(.ant-dropdown-hidden)',
          )
        )
          port.postMessage({ kind: 'exit' })
      })
      port.postMessage({ kind: 'mounted' })
    } catch {
      port.postMessage({ kind: 'unavailable' })
    }
  }
})()
