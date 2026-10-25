(() => {
  if (globalThis.__kmm) return;
  let action = null;
  let sequence = 0;
  let pointer = null;
  let pointerTarget = null;
  const fields = 'input,textarea,select,[contenteditable]:not([contenteditable="false"]),[role~="textbox"],[role~="searchbox"],[role~="combobox"],[role~="spinbutton"]';
  const text = element => {
    if (element.isContentEditable || element.closest(fields) || element.querySelector(fields)) return "";
    return (element.textContent || "").replace(/\s+/g, " ").trim();
  };
  const rectangle = element => {
    const r = element.getBoundingClientRect();
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  };
  const viewport = () => ({ width: innerWidth, height: innerHeight, dpr: devicePixelRatio });
  const visible = element => {
    if (!(element instanceof Element) || !element.isConnected || element.ownerDocument !== document) return false;
    const style = getComputedStyle(element);
    const r = rectangle(element);
    return r.width > 0 && r.height > 0 && style.visibility === "visible" &&
      style.display !== "none" && element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
      !element.closest('[inert],[aria-hidden="true"]');
  };
  const inspect = element => {
    if (!(element instanceof Element) || !element.isConnected || element.ownerDocument !== document) return null;
    return {
      bounds: rectangle(element), visible: visible(element),
      disabled: element.matches(":disabled") || !!element.closest('[aria-disabled="true"]'),
      editable: element.isContentEditable || (element.matches("input,textarea") && !element.readOnly),
      text: [...text(element)].slice(0, 300).join(""),
      truncated: [...text(element)].length > 300,
    };
  };
  const same = (a, b) => Object.keys(a).every(key => Math.abs(a[key] - b[key]) < 0.01);
  const active = () => {
    if (document.visibilityState !== "visible" || !document.hasFocus()) throw new Error("Browser document is not focused");
    if (!visualViewport || visualViewport.scale !== 1 || visualViewport.offsetLeft !== 0 || visualViewport.offsetTop !== 0)
      throw new Error("Pinch zoom and displaced visual viewports are unsupported");
  };
  const check = current => {
    active();
    const info = inspect(current.target);
    if (!info || !info.visible || info.disabled) throw new Error("Target is missing, hidden or disabled");
    if (!current.expected.isConnected || current.expected.ownerDocument !== document) throw new Error("Expected element is stale");
    if (text(current.expected) === current.expectedText) throw new Error("Expected text is already present before the click");
    const r = info.bounds;
    const point = { x: r.x + r.width / 2, y: r.y + r.height / 2 };
    if (point.x < 0 || point.y < 0 || point.x >= innerWidth || point.y >= innerHeight)
      throw new Error("Target is outside the viewport; scroll explicitly before clicking");
    let hit = document.elementFromPoint(point.x, point.y);
    while (hit && hit.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(point.x, point.y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    if (hit !== current.target && !current.target.contains(hit)) throw new Error("Target is obstructed");
    return { bounds: r, point, viewport: viewport() };
  };
  const stable = async current => {
    active();
    await new Promise(requestAnimationFrame);
    const a = check(current);
    await new Promise(requestAnimationFrame);
    const b = check(current);
    if (!same(a.bounds, b.bounds) || !same(a.viewport, b.viewport)) throw new Error("Target or viewport is moving");
    return b;
  };
  addEventListener("pointermove", event => {
    if (!event.isTrusted) return;
    pointer = { x: event.clientX, y: event.clientY, time_stamp: event.timeStamp };
    pointerTarget = event.composedPath()[0];
  }, true);
  addEventListener("click", event => {
    if (action && action.dispatching && event.isTrusted && event.button === 0 && event.composedPath().includes(action.target)) action.clickReceived = true;
  }, true);
  globalThis.__kmm = {
    inspect,
    state: () => ({
      focused: document.hasFocus(), visible: document.visibilityState === "visible", viewport: viewport(),
      local_evaluation: location.protocol === "http:" && location.hostname === "127.0.0.1" &&
        !!document.querySelector('meta[name="kmm-evaluation"][content="1"]'),
    }),
    arm: async (target, expected, expectedText) => {
      if (action) throw new Error("A browser action is already armed");
      const current = { target, expected, expectedText, clickReceived: false, dispatching: false, id: ++sequence };
      action = current;
      // Abandoned actions cannot keep recording clicks indefinitely.
      current.timer = setTimeout(() => { if (action === current) action = null; }, 11000);
      let initial;
      try {
        initial = await stable(current);
      } catch (error) {
        globalThis.__kmm.finish(current.id);
        throw error;
      }
      if (action !== current) throw new Error("Browser action expired or document changed");
      current.initial = initial;
      return { ...initial, ...globalThis.__kmm.state(), action_id: current.id };
    },
    revalidate: async id => {
      if (!action || action.id !== id) throw new Error("Browser action expired or document changed");
      const current = await stable(action);
      if (!same(current.bounds, action.initial.bounds) || !same(current.viewport, action.initial.viewport))
        throw new Error("Target or viewport changed after preparation");
      return current;
    },
    pointer: () => pointer && ({ ...pointer, target_matches: !!action &&
      (pointerTarget === action.target || action.target.contains(pointerTarget)) }),
    beginDispatch: id => {
      if (!action || action.id !== id) throw new Error("Browser action expired or document changed");
      const current = check(action);
      if (!same(current.bounds, action.initial.bounds) || !same(current.viewport, action.initial.viewport))
        throw new Error("Target or viewport changed after preparation");
      action.clickReceived = false;
      action.dispatching = true;
      return true;
    },
    status: id => {
      if (!action || action.id !== id) throw new Error("Browser action expired or document changed");
      if (!action.expected.isConnected) throw new Error("Expected element is stale");
      return { click_received: action.clickReceived, expected: text(action.expected) === action.expectedText };
    },
    finish: id => {
      if (action && (id === undefined || action.id === id)) {
        clearTimeout(action.timer);
        action = null;
      }
      return true;
    },
  };
})();
