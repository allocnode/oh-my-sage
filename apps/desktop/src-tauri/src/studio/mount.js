window.mountSageEditor({
  async start(session, restore, archiveRead) {
    const graph = Jd.graphTool
    // The vendor attaches actions to the nested label, not the menu item.
    // Disabling just the outer item leaves the click handler reachable.
    window.sageMenu = (items, unsupported) =>
      items.map((item) => {
        if (!window.sageCatalogOnly && !(window.sageLegacy && unsupported.includes(item.key))) return item
        return {
          ...item,
          disabled: true,
          label: o.cloneElement(item.label, {
            onClick: undefined,
            title: '升级家庭服务后可用',
          }),
        }
      })
    const retry = (onClick) =>
      o.createElement('button', { className: 'sage-retry', type: 'button', onClick }, '重新读取')
    graph.logError = (refresh) =>
      o.createElement(
        'div',
        { className: 'sage-log-error', role: 'alert' },
        window.sageLegacy
          ? '日志没读全。当前家庭服务可能无法返回较大的日志页，请检查连接或升级家庭服务。'
          : '日志没读全，暂时无法回放。',
        retry(refresh),
      )

    // A missing graph is not an empty graph. Bind editing shortcuts only to
    // a loaded array, including the editor's deliberately empty new drafts.
    graph.useDrawing = (id) => {
      const [result, finish] = o.useState(null)
      const [attempt, again] = o.useReducer((value) => value + 1, 0)
      o.useEffect(() => {
        let active = true
        const complete = (ok) => {
          if (active) finish({ id, attempt, ok })
        }
        graph.setGraphConfig(id).then(
          () => complete(graph.id === id && Array.isArray(graph.getGraph(id))),
          () => complete(false),
        )
        return () => {
          active = false
        }
      }, [id, attempt])
      const status = result?.id === id && result.attempt === attempt ? result.ok : null
      o.useEffect(() => {
        if (!status) return
        Jd.setRoot(Un)
        Jd.eventManagerTool.bindEvent()
        return () => Jd.eventManagerTool.unBindEvent()
      }, [id, status])
      if (status) return null
      return o.createElement(
        'div',
        { className: 'graph' },
        status == null
          ? o.createElement(zv, { loading: true })
          : o.createElement(
              'div',
              { className: 'sage-load-error', role: 'alert' },
              o.createElement('h3', null, '没能打开这条自动化'),
              o.createElement('p', null, '没有读到卡片。请检查家庭服务的连接，再试一次。'),
              retry(again),
            ),
      )
    }

    // Keep the unsaved marker until the matching write has succeeded. A
    // delayed reply must not mark later edits or a reopened tab as saved.
    const save = graph.save.bind(graph)
    const pending = new Map()
    Pi(Ti.ADD_CHANGED_TAB, ({ id = graph.id } = {}) => {
      const task = pending.get(id)
      if (task && !task.recording) task.changed = true
    })
    graph.sageCurrent = (id) => {
      const task = pending.get(id)
      return graph.id === id && task && !task.changed && task.nodes === graph.getGraph(id)
    }
    graph.recordCleanup = (id, removed) => {
      if (!graph.sageCurrent(id)) return
      const task = pending.get(id)
      // Updating the undo stack also emits ADD_CHANGED_TAB synchronously.
      task.recording = true
      try {
        Jd.actionManager.pushVarCleanAction(removed)
      } finally {
        task.recording = false
      }
    }
    graph.save = async () => {
      if (window.sageCatalogOnly) return window.sageUnsupported()
      const id = graph.id
      const nodes = graph.getGraph(id)
      if (!id || !Array.isArray(nodes) || pending.has(id)) return
      const task = { nodes, changed: false }
      pending.set(id, task)
      try {
        const timestamp = await save()
        if (!timestamp) return
        // The gateway still needs the old rule's variables if setGraph fails.
        // Reuse the editor's undo-aware cleanup only after a confirmed commit.
        if (graph.sageCurrent(id)) {
          try {
            const { removedCount, failedCount } = await Jd.varTool.saveAndClean(id)
            if (failedCount) oo.warn('自动化已保存，部分未使用的变量没能清理。')
            else if (removedCount) oo.warn(`已清理 ${removedCount} 个未使用的本规则变量。`)
          } catch {
            oo.warn('自动化已保存，部分未使用的变量没能清理。')
          }
        }
        if (!task.changed && graph.getGraph(id) === nodes) {
          if (graph.id === id) graph.graphConfig.userData.lastUpdateTime = timestamp
          Ri(Ti.REMOVE_CHANGED_TAB, id)
          oo.success('保存成功')
        }
        update()
      } catch (error) {
        if (!['editor_conflict', 'editor_update', 'write_unknown'].includes(error?.message))
          oo.error('保存失败，修改仍在当前标签页。')
      } finally {
        pending.delete(id)
      }
    }
    window.sageReading?.(Jd, sp, tu)
    const closePalette = () => {
      if (!document.documentElement.classList.contains('sage-show-cards')) return
      document.documentElement.classList.remove('sage-show-cards')
      document.querySelector('.sage-cards')?.setAttribute('aria-expanded', 'false')
    }
    const layout = () => {
      const slim = innerWidth <= 620
      $n.left = slim ? 0 : innerWidth <= 980 ? 176 : 200
      $n.top = slim ? 124 : 96
      document.documentElement.style.setProperty('--sider-width', $n.left + 'px')
      document.documentElement.style.setProperty('--tool-bar-height', $n.top - 40 + 'px')
      if (!slim) closePalette()
    }
    layout()
    window.addEventListener('resize', layout, true)
    window.sageToggleCards = (event) => {
      const open = document.documentElement.classList.toggle('sage-show-cards')
      event.currentTarget.setAttribute('aria-expanded', String(open))
    }
    window.addEventListener(
      'pointerdown',
      (e) => {
        if (!e.target.closest?.('.graph-ele,.sage-cards')) closePalette()
      },
      true,
    )
    window.addEventListener(
      'pointerup',
      (e) => {
        if (e.target.closest?.('.panel')) closePalette()
      },
      true,
    )
    window.addEventListener(
      'keydown',
      (e) => {
        if (e.key === 'Escape' && document.documentElement.classList.contains('sage-show-cards')) {
          e.preventDefault()
          closePalette()
          document.querySelector('.sage-cards')?.focus()
        }
      },
      true,
    )
    await Promise.all([Jr.kd.init(session), Jr.ut.init()])
    // An export reads the stored data, never the measured UI geometry or
    // open drafts. Keep the active drawing's revision and caches intact.
    Jr.kd.generateBackup = async () => {
      const archive = new Jr.kd.constructor()
      await archive.init({ callAPI: archiveRead })
      try {
        return await archive.generateBackup()
      } finally {
        await archive.deinit()
      }
    }
    const load = Jr.kd.loadBackup.bind(Jr.kd)
    Jr.kd.loadBackup = (file) => restore(() => load(file))
    Jd.gateway.server = session
    await Jd.gateway.getDevList()
    window._isMounted = true
    By.render(o.createElement(nm.ZP, { locale: tm.Z }, o.createElement(Dy, null)))
  },
  measure(nodes) {
    // Older hand-authored rules can omit size. Ask the editor itself how
    // large each card is before it builds the view box or draws a wire.
    for (const node of nodes) {
      const pos = node.cfg?.pos
      if (!pos || (pos.width > 0 && pos.height > 0)) continue
      const copy = { ...node, cfg: { ...node.cfg, pos: { ...pos } } }
      Jd.sizeTool.run(copy)
      for (const key of ['width', 'height']) {
        if (!(pos[key] > 0) && copy.cfg.pos[key] > 0) pos[key] = copy.cfg.pos[key]
      }
    }
  },
  async insert({ did, role, siid, piid, aiid, eiid, graph: selected, variable, label }) {
    function append(role, props, did, urn, label) {
      const last = Jd.data.at(-1)?.cfg?.pos
      const card = Jd.appendInstance({
        did,
        urn,
        type: role,
        x: (last?.x ?? 0) + (last ? (last.width || 220) + 60 : 0),
        y: last?.y ?? 0,
        isTiHuan: { props, deviceType: role },
      })
      if (!card) return false
      if (label && card.cfg) card.cfg.name = label.slice(0, 60)
      requestAnimationFrame(() => Jd.transformTool.moveElementToCenter(card.id))
      return true
    }
    if (role === 'vrfPreset') {
      const id = Jd.graphTool.id
      if (
        !id ||
        window.sageGraphId(id) !== selected ||
        !document.querySelector('.graph-toolbar') ||
        Jd.settings.replaceDeviceCardId ||
        !variable ||
        typeof variable !== 'string' ||
        typeof label !== 'string'
      )
        return false
      const props = {
        scope: 'R' + id,
        id: variable,
        elements: [{ type: 'const', value: 'now()' }],
      }
      return append('varSetNumber', props, undefined, undefined, label)
    }
    if (
      !['deviceInput', 'deviceInputSetVar', 'deviceGet', 'deviceGetSetVar', 'deviceOutput'].includes(role) ||
      !document.querySelector('.graph-toolbar') ||
      Jd.settings.replaceDeviceCardId ||
      !Jd.graphTool.id
    )
      return false
    const device = Jd.gateway.data.devList.find((d) => d.did === did)
    if (!device?.urn?.startsWith('urn:miot-spec-v2:device:')) return false
    const ids = Object.entries({ piid, aiid, eiid }).filter(([, v]) => v != null)
    if (ids.length !== 1 || ![siid, ids[0][1]].every((v) => Number.isSafeInteger(v) && v > 0)) return false
    const props = { siid, [ids[0][0]]: ids[0][1] }
    // Match the native picker's sequence. Rendering a port before its
    // specification loads can unmount the entire canvas.
    const graph = Jd.graphTool.id
    const cached = Jd.gateway.data.urnMap[device.urn]
    if (!Array.isArray(cached?.action)) await Jd.gateway.getDeviceDetail(device.urn)
    if (
      Jd.graphTool.id !== graph ||
      Jd.settings.replaceDeviceCardId ||
      !document.querySelector('.graph-toolbar') ||
      !Array.isArray(Jd.gateway.data.urnMap[device.urn]?.action)
    )
      return false
    return append(role, props, did, device.urn)
  },
  current() {
    const cfg = Jd.graphTool?.graphConfig
    if (
      !cfg?.id ||
      !Array.isArray(Jd.graphTool.getGraph(cfg.id)) ||
      !document.querySelector('.graph-toolbar')
    )
      return null
    return { id: cfg.id, cfg, nodes: Jd.data }
  },
})
