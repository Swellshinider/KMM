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
  const scrollable = (element, axis) => {
    const style = getComputedStyle(element);
    const horizontal = axis === "horizontal";
    const overflow = horizontal ? style.overflowX : style.overflowY;
    const extent = horizontal ? element.scrollWidth - element.clientWidth : element.scrollHeight - element.clientHeight;
    return extent > 1 && (overflow === "auto" || overflow === "scroll");
  };
  // The element that would consume a wheel event over `element`.
  const scroller = (element, axis) => {
    for (let node = element; node; node = node.parentElement || node.getRootNode().host) {
      if (node === document.documentElement || node === document.body) break;
      if (scrollable(node, axis)) return node;
    }
    return document.scrollingElement;
  };
  const offsets = element => ({
    left: element.scrollLeft, top: element.scrollTop,
    max_left: element.scrollWidth - element.clientWidth, max_top: element.scrollHeight - element.clientHeight,
  });
  const fillable = element => !element.disabled && !element.readOnly && (element instanceof HTMLTextAreaElement ||
    (element instanceof HTMLInputElement && ["text", "search", "url", "tel", "email", "password", "number"].includes(element.type)));
  const focusedElement = () => {
    let element = document.activeElement;
    while (element && element.shadowRoot && element.shadowRoot.activeElement) element = element.shadowRoot.activeElement;
    return element;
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
    if (current.expected) {
      if (!current.expected.isConnected || current.expected.ownerDocument !== document) throw new Error("Expected element is stale");
      if (text(current.expected) === current.expectedText) throw new Error("Expected text is already present before the click");
    }
    const r = info.bounds;
    let box = r;
    if (current.kind === "scroll") {
      // Aim at the visible part of the scroll area; a page or list is usually taller than the viewport.
      const left = Math.max(r.x, 0), top = Math.max(r.y, 0);
      const right = Math.min(r.x + r.width, innerWidth), bottom = Math.min(r.y + r.height, innerHeight);
      if (right - left < 1 || bottom - top < 1) throw new Error("Scroll area is outside the viewport");
      box = { x: left, y: top, width: right - left, height: bottom - top };
    }
    const point = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    if (point.x < 0 || point.y < 0 || point.x >= innerWidth || point.y >= innerHeight)
      throw new Error("Target is outside the viewport; scroll explicitly before clicking");
    let hit = document.elementFromPoint(point.x, point.y);
    while (hit && hit.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(point.x, point.y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    if (current.kind === "scroll") {
      if (!hit || scroller(hit, current.axis) !== current.target) throw new Error("Another scrollable area is under the pointer");
    } else if (hit !== current.target && !current.target.contains(hit)) throw new Error("Target is obstructed");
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
  addEventListener("wheel", event => {
    if (action && action.dispatching && event.isTrusted && event.composedPath().includes(action.target)) action.wheelReceived = true;
  }, { capture: true, passive: true });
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
    // kind: "click" needs an expected element; "field" and "scroll" take expected = null.
    arm: async (target, expected, expectedText, kind = "click", axis = "vertical") => {
      if (action) throw new Error("A browser action is already armed");
      if (kind === "field" && !fillable(target)) throw new Error("Target is not a fillable text field");
      if (kind === "scroll") {
        target = scroller(target, axis);
        if ((axis === "horizontal" ? offsets(target).max_left : offsets(target).max_top) < 1)
          throw new Error("Nothing to scroll in that direction");
      }
      const current = { target, expected, expectedText, kind, axis, clickReceived: false, wheelReceived: false, dispatching: false, id: ++sequence };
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
      return { ...initial, ...globalThis.__kmm.state(), action_id: current.id, scroll: kind === "scroll" ? offsets(target) : null };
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
      action.wheelReceived = false;
      action.dispatching = true;
      return true;
    },
    status: id => {
      if (!action || action.id !== id) throw new Error("Browser action expired or document changed");
      if (action.expected && !action.expected.isConnected) throw new Error("Expected element is stale");
      return {
        click_received: action.clickReceived,
        expected: action.expected ? text(action.expected) === action.expectedText : true,
        focused: focusedElement() === action.target,
        wheel_received: action.wheelReceived,
        scroll: action.kind === "scroll" ? offsets(action.target) : null,
      };
    },
    // Reports only whether the value matches and its length; the value itself never leaves the page.
    fieldValue: (id, value) => {
      if (!action || action.id !== id || action.kind !== "field" || !action.target.isConnected)
        throw new Error("Browser action expired or document changed");
      const current = action.target.value;
      return { value_matches: current === value, length: [...current].length };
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
