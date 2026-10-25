// Opt-in desktop checks. Never imported by cargo test; all native clicks use KMM.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { access, appendFile, mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const timeoutMs = 15000;
const sleep = ms => new Promise(resolveSleep => setTimeout(resolveSleep, ms));
const help = `Opt-in KMM browser evaluation (Windows, Node 24+, desktop required).

  node tests/browser_eval.mjs --browser chrome --transport both
  node tests/browser_eval.mjs --browser edge --transport http --binary target/release/kernel-mouse-move.exe
  node tests/browser_eval.mjs --self-test

Opens one disposable visible window on the primary monitor. Keep it focused.
Ctrl+Alt+F9 stops KMM input. No personal browser profile is opened.
Profiles and JSONL reports remain under target/browser-eval/.
--browser is chrome (default) or edge; --transport is stdio, http, or both (default).
`;

function options(args) {
  const parsed = { browser: 'chrome', transport: 'both', binary: join(root, 'target/debug/kernel-mouse-move.exe') };
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === '--help' || arg === '-h') return { help: true };
    if (arg === '--self-test') return { selfTest: true };
    if (!['--browser', '--transport', '--binary'].includes(arg) || !args[index + 1]) throw new Error(`Invalid argument: ${arg}`);
    parsed[arg.slice(2)] = args[++index];
  }
  assert(['chrome', 'edge'].includes(parsed.browser), '--browser must be chrome or edge');
  assert(['stdio', 'http', 'both'].includes(parsed.transport), '--transport must be stdio, http, or both');
  parsed.binary = resolve(root, parsed.binary);
  return parsed;
}

function decodeTool(result) {
  assert(!result.isError, `MCP tool failed: ${result.content?.find(item => item.type === 'text')?.text || 'no diagnostic'}`);
  if (result.structuredContent !== undefined) return result.structuredContent;
  return JSON.parse(result.content.find(item => item.type === 'text').text);
}

function decodeHttp(body, type, id) {
  if (type.includes('application/json')) return JSON.parse(body);
  const messages = body.replaceAll('\r\n', '\n').split('\n\n').flatMap(block => {
    const data = block.split('\n').filter(line => line.startsWith('data:')).map(line => line.slice(5).trimStart()).join('\n');
    return data ? [JSON.parse(data)] : [];
  });
  const response = messages.find(message => message.id === id);
  assert(response, 'HTTP event stream did not include the requested response');
  return response;
}

async function until(check, description, duration = timeoutMs) {
  const deadline = performance.now() + duration;
  while (performance.now() < deadline) {
    const value = await check();
    if (value) return value;
    await sleep(40);
  }
  throw new Error(`Timed out waiting for ${description}`);
}

function startProcess(command, args, extra = {}) {
  const child = spawn(command, args, { cwd: root, windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'], ...extra });
  child.startError = null;
  child.on('error', error => { child.startError = error; });
  return child;
}

async function terminate(child) {
  if (!child || child.exitCode !== null || child.startError) return;
  const exited = once(child, 'exit').catch(() => {});
  child.kill();
  await Promise.race([exited, sleep(2000)]);
}

async function closeOwnedBrowser(profile, browser, connection) {
  if (!connection) {
    try {
      const [portText, endpoint] = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).trim().split(/\r?\n/);
      const port = Number(portText);
      if (Number.isInteger(port) && port > 0 && port < 65536 && /^\/devtools\/browser\/[\w-]+$/.test(endpoint)) {
        connection = await Cdp.connect(`ws://127.0.0.1:${port}${endpoint}`);
      }
    } catch { /* Startup may fail before a debugging endpoint exists. */ }
  }
  if (connection) {
    await connection.call('Browser.close').catch(() => {});
    connection.close();
  }
  await terminate(browser);
  // Chrome may replace its launcher PID; match only this run's exact profile.
  const script = `
$ownedProfile = [IO.Path]::GetFullPath($env:KMM_EVAL_OWNED_PROFILE)
Get-CimInstance Win32_Process -Filter "Name = 'chrome.exe' OR Name = 'msedge.exe'" | ForEach-Object {
  $ownedProcess = $_
  if (-not $ownedProcess.CommandLine) { return }
  $match = [regex]::Match($ownedProcess.CommandLine, '(?:^|\\s)(?:"--user-data-dir=([^"]+)"|--user-data-dir="([^"]+)"|--user-data-dir=([^\\s"]+))(?=\\s|$)')
  if ($match.Success) {
    $candidate = @($match.Groups[1].Value, $match.Groups[2].Value, $match.Groups[3].Value) | Where-Object { $_ }
    try {
      if ([string]::Equals([IO.Path]::GetFullPath($candidate), $ownedProfile, [StringComparison]::OrdinalIgnoreCase)) {
        Stop-Process -Id $ownedProcess.ProcessId -Force -ErrorAction SilentlyContinue
      }
    } catch { }
  }
}
`;
  const cleanup = startProcess('powershell.exe', ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', script], {
    stdio: 'ignore', env: { ...process.env, KMM_EVAL_OWNED_PROFILE: resolve(profile) },
  });
  await Promise.race([once(cleanup, 'exit').catch(() => {}), sleep(5000)]);
  await terminate(cleanup);
}

class Cdp {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 0;
    this.calls = 0;
    this.pending = new Map();
    socket.addEventListener('message', event => {
      const response = JSON.parse(String(event.data));
      const pending = this.pending.get(response.id);
      if (!pending) return;
      this.pending.delete(response.id);
      clearTimeout(pending.timer);
      if (response.error) pending.reject(new Error(`Fixture CDP: ${response.error.message}`));
      else pending.resolve(response.result);
    });
    socket.addEventListener('close', () => this.rejectPending('Fixture CDP connection closed'));
    socket.addEventListener('error', () => this.rejectPending('Fixture CDP connection failed'));
  }
  static async connect(endpoint) {
    const url = new URL(endpoint);
    assert(['127.0.0.1', 'localhost'].includes(url.hostname), 'CDP endpoint must be loopback');
    url.hostname = '127.0.0.1';
    const socket = new WebSocket(url);
    await new Promise((resolveOpen, reject) => {
      const timer = setTimeout(() => { socket.close(); reject(new Error('Fixture CDP open timed out')); }, 5000);
      socket.addEventListener('open', () => { clearTimeout(timer); resolveOpen(); }, { once: true });
      socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('Fixture CDP open failed')); }, { once: true });
    });
    return new Cdp(socket);
  }
  rejectPending(reason) {
    for (const pending of this.pending.values()) { clearTimeout(pending.timer); pending.reject(new Error(reason)); }
    this.pending.clear();
  }
  call(method, params = {}) {
    this.calls++;
    const id = ++this.nextId;
    return new Promise((resolveCall, reject) => {
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`Fixture CDP timed out: ${method}`)); }, 5000);
      this.pending.set(id, { resolve: resolveCall, reject, timer });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async evaluate(expression) {
    const response = await this.call('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    assert(!response.exceptionDetails, 'Fixture evaluation threw an exception');
    return response.result.value;
  }
  close() { this.rejectPending('Fixture CDP client closed'); this.socket.close(); }
}

class Mcp {
  constructor(child, transport) {
    this.child = child;
    this.transport = transport;
    this.nextId = 0;
    this.calls = 0;
    this.pending = new Map();
    this.endpoint = null;
    this.session = null;
    this.diagnostics = '';
    this.stderr = createInterface({ input: child.stderr });
    this.stderr.on('line', line => {
      const endpoint = line.match(/^Streamable HTTP MCP endpoint: (http:\/\/127\.0\.0\.1:\d+\/mcp)$/);
      if (endpoint) this.endpoint = endpoint[1];
      else this.diagnostics = `${this.diagnostics}\n${line}`.slice(-1500);
    });
    this.stdout = createInterface({ input: child.stdout });
    this.stdout.on('line', line => {
      if (transport !== 'stdio') return;
      let response;
      try { response = JSON.parse(line); } catch { this.rejectPending('KMM stdout contained non-JSON data'); return; }
      const pending = this.pending.get(response.id);
      if (!pending) return;
      this.pending.delete(response.id);
      clearTimeout(pending.timer);
      if (response.error) pending.reject(new Error(`MCP ${response.error.code}: ${response.error.message}`));
      else pending.resolve(response.result);
    });
    child.on('exit', code => this.rejectPending(`KMM exited (${code})${this.diagnostics}`));
    child.stdin.on('error', () => this.rejectPending('KMM input pipe closed'));
  }
  rejectPending(reason) {
    for (const pending of this.pending.values()) { clearTimeout(pending.timer); pending.reject(new Error(reason)); }
    this.pending.clear();
  }
  async initialize() {
    if (this.transport === 'http') {
      await until(() => {
        if (this.child.startError) throw this.child.startError;
        if (this.child.exitCode !== null) throw new Error(`KMM exited during startup${this.diagnostics}`);
        return this.endpoint;
      }, 'KMM HTTP endpoint');
    }
    const result = await this.request('initialize', {
      protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'kmm-disposable-evaluation', version: '1' },
    });
    assert(result.protocolVersion, 'MCP did not negotiate a version');
    await this.notify('notifications/initialized');
    const listed = await this.request('tools/list');
    const names = listed.tools.map(tool => tool.name).sort();
    for (const name of ['get_mouse_position', 'move_mouse', 'click_mouse', 'scroll_mouse', 'observe_browser', 'click_element']) {
      assert(names.includes(name), `Missing MCP tool: ${name}`);
    }
  }
  async http(message, signal) {
    const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream', 'mcp-protocol-version': '2025-11-25' };
    if (this.session) headers['mcp-session-id'] = this.session;
    const requestSignal = signal ? AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)]) : AbortSignal.timeout(timeoutMs);
    const response = await fetch(this.endpoint, { method: 'POST', headers, body: JSON.stringify(message), signal: requestSignal });
    if (response.headers.has('mcp-session-id')) this.session = response.headers.get('mcp-session-id');
    assert(response.ok, `MCP HTTP status ${response.status}`);
    const body = await response.text();
    if (!('id' in message)) return;
    const decoded = decodeHttp(body, response.headers.get('content-type') || '', message.id);
    if (decoded.error) throw new Error(`MCP ${decoded.error.code}: ${decoded.error.message}`);
    return decoded.result;
  }
  request(method, params = {}, signal) {
    this.calls++;
    const id = ++this.nextId;
    const message = { jsonrpc: '2.0', id, method, params };
    if (this.transport === 'http') return this.http(message, signal);
    return new Promise((resolveRequest, reject) => {
      if (this.child.startError) { reject(this.child.startError); return; }
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`MCP timed out: ${method}${this.diagnostics}`)); }, timeoutMs);
      this.pending.set(id, { resolve: resolveRequest, reject, timer });
      this.child.stdin.write(`${JSON.stringify(message)}\n`, error => {
        if (error) { clearTimeout(timer); this.pending.delete(id); reject(error); }
      });
    });
  }
  async notify(method, params = {}) {
    const message = { jsonrpc: '2.0', method, params };
    if (this.transport === 'http') await this.http(message);
    else this.child.stdin.write(`${JSON.stringify(message)}\n`);
  }
  async tool(name, args = {}) { return decodeTool(await this.request('tools/call', { name, arguments: args })); }
  startTool(name, args = {}) {
    const controller = new AbortController();
    const promise = this.request('tools/call', { name, arguments: args }, controller.signal).then(decodeTool);
    const id = this.nextId;
    return { id, promise, abandon: () => {
      controller.abort();
      const pending = this.pending.get(id);
      if (pending) {
        clearTimeout(pending.timer);
        this.pending.delete(id);
        pending.reject(new Error('Evaluation abandoned the cancelled response'));
      }
    } };
  }
  async cancel(action) {
    try { await this.notify('notifications/cancelled', { requestId: action.id, reason: 'Disposable movement cancellation check' }); }
    finally { action.abandon(); }
  }
  async deleteSession(action) {
    assert.equal(this.transport, 'http');
    assert(this.session, 'Session deletion requires an initialized HTTP session');
    try {
      const response = await fetch(this.endpoint, {
        method: 'DELETE', headers: { 'mcp-session-id': this.session, 'mcp-protocol-version': '2025-11-25' },
        signal: AbortSignal.timeout(2000),
      });
      assert(response.ok, `HTTP session deletion status ${response.status}`);
      this.session = null;
    } finally { action.abandon(); }
  }
  async close() {
    if (this.transport === 'http' && this.session && this.child.exitCode === null) {
      await fetch(this.endpoint, { method: 'DELETE', headers: { 'mcp-session-id': this.session }, signal: AbortSignal.timeout(2000) }).catch(() => {});
    }
    this.child.stdin.end();
    this.rejectPending('Evaluation client closed');
    this.stdout.close();
    this.stderr.close();
    await terminate(this.child);
  }
}

async function browserPath(name) {
  const relative = name === 'edge' ? 'Microsoft/Edge/Application/msedge.exe' : 'Google/Chrome/Application/chrome.exe';
  const roots = [process.env.ProgramFiles, process.env['ProgramFiles(x86)'], process.env.LOCALAPPDATA].filter(Boolean);
  for (const path of roots.map(directory => join(directory, relative))) {
    try { await access(path); return path; } catch { /* Check the next standard installation location. */ }
  }
  throw new Error(`${name} was not found in standard Windows installation locations`);
}

async function fixtureServer() {
  const html = await readFile(join(root, 'tests/fixtures/browser/index.html'));
  const server = createServer((request, response) => {
    if (request.url !== '/') { response.writeHead(404); response.end(); return; }
    response.writeHead(200, {
      'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store',
      'content-security-policy': "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'none'",
    });
    response.end(html);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return { server, url: `http://127.0.0.1:${server.address().port}/` };
}

function references(state) {
  assert.equal(typeof state.current_tab, 'string', 'observe_browser must identify current_tab');
  const target = state.elements.find(element => element.role === 'button' && element.name === 'Increment counter');
  const counter = state.elements.find(element => element.role === 'status' && element.name === 'Counter');
  assert(target && counter, 'Observation must include the labelled button and status region');
  return { tab_id: state.current_tab, element_id: target.element_id, counter_id: counter.element_id };
}

async function runSuite(mcp, fixture, transport, report) {
  let successes = 0;
  let firstClickReference;
  const setup = async config => {
    await fixture.evaluate(`window.kmmEval.reset(); window.kmmEval.configure(${JSON.stringify(config || {})}); true`);
    await fixture.evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))');
  };
  const snapshot = () => fixture.evaluate('window.kmmEval.snapshot()');
  const park = async () => {
    await mcp.tool('move_mouse', { x: 20, y: 20, duration_ms: 100 });
  };
  const click = (ref, text = 'Count: 1') => mcp.tool('click_element', {
    tab_id: ref.tab_id, element_id: ref.element_id, expect: { element_id: ref.counter_id, text },
  });
  const trial = async (name, operation) => {
    const began = performance.now();
    const calls = mcp.calls;
    const cdpCalls = fixture.calls;
    try {
      const result = await operation();
      const record = { transport, scenario: name, success: true, latency_ms: Math.round((performance.now() - began) * 100) / 100,
        mcp_calls: mcp.calls - calls, fixture_cdp_calls: fixture.calls - cdpCalls, action: result || null };
      await appendFile(report, `${JSON.stringify(record)}\n`);
      console.log(`PASS ${transport}: ${name} (${record.latency_ms} ms)`);
      successes++;
    } catch (error) {
      await appendFile(report, `${JSON.stringify({ transport, scenario: name, success: false, latency_ms: performance.now() - began, error: error.message })}\n`);
      throw new Error(`${transport}/${name}: ${error.message}`, { cause: error });
    }
  };
  const assertNoClick = async result => {
    assert.equal(result.command, 'not_sent');
    assert.equal(result.result, 'unconfirmed');
    const received = await snapshot();
    assert.equal(received.clicks, 0);
    assert.equal(received.events.filter(event => event.type === 'pointerdown').length, 0);
  };

  await trial('compact observation and stable identifiers', async () => {
    await setup();
    const first = await mcp.tool('observe_browser');
    const second = await mcp.tool('observe_browser');
    assert.equal(references(first).element_id, references(second).element_id);
    assert(first.elements.length <= 50);
    assert(first.elements.every(element => element.name.length <= 160 && element.text.length <= 300));
    const filtered = await mcp.tool('observe_browser', { query: 'Increment counter' });
    assert(filtered.elements.some(element => element.name === 'Increment counter'));
    return { observation_bytes: Buffer.byteLength(JSON.stringify(first)), elements: first.elements.length };
  });
  await trial('query matches visible text when accessible name differs', async () => {
    await setup({ differentAccessibleName: true });
    const filtered = await mcp.tool('observe_browser', { query: 'Increment counter' });
    const target = filtered.elements.find(element => element.role === 'button' && element.name === 'Commit');
    assert(target, 'Visible text query must retain the button with accessible name Commit');
    assert(target.text.includes('Increment counter'));
    assert.equal((await snapshot()).clicks, 0);
    return { elements: filtered.elements.length, matched_name: target.name };
  });
  await trial('field contents are excluded from observations', async () => {
    await setup();
    await fixture.evaluate(`(() => {
      for (const [tag, label] of [['textarea', 'Notes'], ['div', 'Editable notes']]) {
        const field = document.createElement(tag);
        field.className = 'kmm-field-check';
        field.setAttribute('aria-label', label);
        if (tag === 'div') { field.contentEditable = 'true'; field.setAttribute('role', 'textbox'); }
        field.textContent = 'Fixture field content';
        document.body.append(field);
      }
      return true;
    })()`);
    try {
      const observed = await mcp.tool('observe_browser', { query: 'notes' });
      assert.equal(observed.elements.filter(element => element.role === 'textbox').length, 2);
      assert(observed.elements.every(element => element.text === ''));
      assert(!JSON.stringify(observed).includes('Fixture field content'));
      return { fields: 2, contents_excluded: true };
    } finally {
      await fixture.evaluate("document.querySelectorAll('.kmm-field-check').forEach(field => field.remove()); true");
    }
  });
  await trial('one native click and confirmed result', async () => {
    await setup();
    firstClickReference = references(await mcp.tool('observe_browser'));
    const result = await click(firstClickReference);
    assert.equal(result.command, 'sent');
    assert.equal(result.event, 'received');
    assert.equal(result.result, 'confirmed');
    const received = await snapshot();
    assert.equal(received.count, 1);
    assert.equal(received.clicks, 1);
    for (const type of ['pointerdown', 'pointerup', 'click']) {
      assert.equal(received.events.filter(event => event.type === type && event.target === 'increment').length, 1, `Exactly one ${type} must reach the target`);
    }
    return { ...result, observed_is_trusted: received.events.find(event => event.type === 'click')?.isTrusted };
  });
  await trial('same reference clicks again without moving or resetting', async () => {
    const result = await click(firstClickReference, 'Count: 2');
    assert.equal(result.command, 'sent');
    assert.equal(result.event, 'received');
    assert.equal(result.result, 'confirmed');
    const received = await snapshot();
    assert.equal(received.count, 2);
    assert.equal(received.clicks, 2);
    for (const type of ['pointerdown', 'pointerup', 'click']) {
      assert.equal(received.events.filter(event => event.type === type && event.target === 'increment').length, 2, `Exactly two ${type} events must reach the target`);
    }
    return result;
  });
  await trial('delayed postcondition', async () => {
    await park(); await setup({ delayMs: 400 });
    const result = await click(references(await mcp.tool('observe_browser')));
    assert.equal(result.result, 'confirmed');
    assert.equal((await snapshot()).clicks, 1);
    return result;
  });
  await trial('already satisfied postcondition does not click', async () => {
    await setup();
    const result = await click(references(await mcp.tool('observe_browser')), 'Count: 0');
    await assertNoClick(result);
    return result;
  });
  await trial('transparent ancestor refuses pressure', async () => {
    await setup();
    const ref = references(await mcp.tool('observe_browser'));
    await fixture.evaluate('window.kmmEval.configure({ transparentAncestor: true }); true');
    const result = await click(ref);
    await assertNoClick(result);
    return result;
  });
  for (const [name, config] of [['overlay', { overlay: true }], ['disabled target', { disabled: true }], ['moving layout', { animate: true }]]) {
    await trial(`${name} refuses pressure`, async () => {
      await park(); await setup(config);
      const result = await click(references(await mcp.tool('observe_browser')));
      await assertNoClick(result);
      return result;
    });
  }
  for (const [name, mutation] of [['replaced target', 'replaceButton'], ['removed target', 'removeButton']]) {
    await trial(`${name} invalidates reference`, async () => {
      await setup();
      const ref = references(await mcp.tool('observe_browser'));
      await fixture.evaluate(`window.kmmEval.${mutation}(); true`);
      const result = await click(ref);
      await assertNoClick(result);
      return result;
    });
  }
  await trial('navigation invalidates reference', async () => {
    await setup();
    const ref = references(await mcp.tool('observe_browser'));
    await fixture.call('Page.reload', { ignoreCache: true });
    await until(async () => { try { return await fixture.evaluate('Boolean(window.kmmEval)'); } catch { return false; } }, 'fixture after reload');
    const result = await click(ref);
    await assertNoClick(result);
    return result;
  });
  await trial('hover relocation refuses pressure', async () => {
    await park(); await setup({ shiftOnHover: true });
    const result = await click(references(await mcp.tool('observe_browser')));
    await assertNoClick(result);
    return result;
  });
  await trial('missing postcondition is unconfirmed without retry', async () => {
    await park(); await setup({ suppressResult: true });
    const result = await click(references(await mcp.tool('observe_browser')));
    assert.equal(result.command, 'sent');
    assert.equal(result.event, 'received');
    assert.equal(result.result, 'unconfirmed');
    assert.equal((await snapshot()).clicks, 1);
    await sleep(300);
    assert.equal((await snapshot()).clicks, 1);
    return result;
  });
  const interruptDuringMovement = async deleteSession => {
    await park(); await setup();
    const warm = await click(references(await mcp.tool('observe_browser')));
    assert.equal(warm.result, 'confirmed', 'Calibration must be warm before interrupting target movement');
    await park(); await setup();
    const ref = references(await mcp.tool('observe_browser'));
    const action = mcp.startTool('click_element', {
      tab_id: ref.tab_id, element_id: ref.element_id, expect: { element_id: ref.counter_id, text: 'Count: 1' },
    });
    const settled = action.promise.then(value => ({ response: value }), error => ({ response_error: error.message }));
    try {
      await until(async () => (await snapshot()).events.some(event => event.type === 'pointermove'), 'first target movement', 3000);
      if (deleteSession) await mcp.deleteSession(action);
      else await mcp.cancel(action);
      const response = await settled;
      const position = deleteSession ? null : await mcp.tool('get_mouse_position');
      await sleep(50);
      const before = await snapshot();
      assert.equal(before.clicks, 0, 'Interrupted movement must not click');
      assert.equal(before.events.filter(event => event.type === 'pointerdown').length, 0, 'Interrupted movement must not press');
      await sleep(250);
      const after = await snapshot();
      assert.equal(after.clicks, 0);
      assert.equal(after.events.length, before.events.length, 'No further page events may arrive after cancellation settles');
      const finalMove = after.events.findLast(event => event.type === 'pointermove');
      assert(finalMove, 'The action must have moved inside the page before interruption');
      if (position) assert.deepEqual(await mcp.tool('get_mouse_position'), position, 'Cursor must stay put after cancellation');
      return { ...response, stopped_for_ms: 250, final_event: { x: finalMove.x, y: finalMove.y, timestamp: finalMove.timestamp }, worker_available: !deleteSession };
    } finally { action.abandon(); }
  };
  await trial('MCP cancellation during movement stops before pressure', () => interruptDuringMovement(false));
  if (transport === 'http') {
    await trial('HTTP session deletion during movement stops before pressure', () => interruptDuringMovement(true));
  }
  return successes;
}

async function run(config) {
  assert.equal(process.platform, 'win32', 'Real browser evaluation currently requires Windows');
  assert(Number(process.versions.node.split('.')[0]) >= 24, 'Node 24 or newer is required');
  await access(config.binary);
  const executable = await browserPath(config.browser);
  const output = join(root, 'target/browser-eval');
  await mkdir(output, { recursive: true });
  const directory = await mkdtemp(join(output, 'run-'));
  const report = join(directory, 'results.jsonl');
  const profile = join(directory, 'profile');
  await mkdir(profile);
  const { server, url } = await fixtureServer();
  let browser, fixture, browserCdp, mcp;
  try {
    console.log(`Opening disposable ${config.browser}. Keep the test window focused; Ctrl+Alt+F9 stops KMM input.`);
    browser = startProcess(executable, [
      `--user-data-dir=${profile}`, '--remote-debugging-address=127.0.0.1', '--remote-debugging-port=0',
      '--no-first-run', '--no-default-browser-check', '--new-window', '--window-position=40,40', '--window-size=1100,800', url,
    ], { windowsHide: false, stdio: 'ignore' });
    const portFile = await until(async () => {
      if (browser.startError) throw browser.startError;
      if (browser.exitCode !== null && browser.exitCode !== 0) throw new Error(`Disposable browser launcher exited (${browser.exitCode})`);
      try { return await readFile(join(profile, 'DevToolsActivePort'), 'utf8'); } catch { return null; }
    }, 'disposable browser debugging port');
    const [portText, browserEndpoint] = portFile.trim().split(/\r?\n/);
    const port = Number(portText);
    assert(Number.isInteger(port) && port > 0 && port < 65536);
    browserCdp = await Cdp.connect(`ws://127.0.0.1:${port}${browserEndpoint}`);
    const pageEndpoint = await until(async () => {
      const response = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(3000) });
      const targets = await response.json();
      return targets.find(target => target.type === 'page' && target.url === url)?.webSocketDebuggerUrl;
    }, 'fixture tab');
    fixture = await Cdp.connect(pageEndpoint);
    await until(async () => { try { return await fixture.evaluate('Boolean(window.kmmEval) && document.hasFocus()'); } catch { return false; } }, 'focused fixture tab');
    const version = await browserCdp.call('Browser.getVersion');
    const viewport = await fixture.evaluate('({ width: innerWidth, height: innerHeight, dpr: devicePixelRatio })');
    await appendFile(report, `${JSON.stringify({ environment: true, browser: config.browser, browser_version: version.product, viewport })}\n`);
    const screenshot = await fixture.call('Page.captureScreenshot', { format: 'png', fromSurface: true, captureBeyondViewport: false });
    await writeFile(join(directory, 'baseline.png'), Buffer.from(screenshot.data, 'base64'));
    const transports = config.transport === 'both' ? ['stdio', 'http'] : [config.transport];
    let passed = 0;
    for (const transport of transports) {
      const args = ['--browser-cdp-port', String(port)];
      if (transport === 'http') args.push('--http', '--port', '0');
      mcp = new Mcp(startProcess(config.binary, args), transport);
      await mcp.initialize();
      passed += await runSuite(mcp, fixture, transport, report);
      await mcp.close();
      mcp = null;
    }
    const skipped = ['other Windows display scales', 'page zoom 125%', 'foreground loss/native overlay', 'secondary-monitor refusal', 'cancellation after pressure', 'global hotkey'];
    if (!transports.includes('http')) skipped.push('HTTP session deletion during movement');
    await appendFile(report, `${JSON.stringify({ summary: true, passed, browser: config.browser, transports, skipped })}\n`);
    console.log(`${passed} checks passed. Report: ${report}`);
    console.log(`Not checked by this runner: ${skipped.join('; ')}.`);
    console.log('isTrusted is recorded as an observation; it does not prove human origin.');
  } finally {
    if (mcp) await mcp.close();
    if (fixture) fixture.close();
    await closeOwnedBrowser(profile, browser, browserCdp);
    server.closeAllConnections();
    await new Promise(resolveClose => server.close(resolveClose));
  }
}

async function selfTest() {
  assert.equal(options([]).transport, 'both');
  assert.equal(options(['--browser', 'edge', '--transport', 'http']).browser, 'edge');
  assert.throws(() => options(['--transport', 'remote']));
  assert.throws(() => options(['--browser']));
  const reply = { jsonrpc: '2.0', id: 7, result: { value: true } };
  assert.deepEqual(decodeHttp(JSON.stringify(reply), 'application/json', 7), reply);
  assert.deepEqual(decodeHttp(`event: message\r\ndata: ${JSON.stringify({ jsonrpc: '2.0', method: 'notification' })}\r\n\r\ndata: ${JSON.stringify(reply)}\r\n\r\n`, 'text/event-stream', 7), reply);
  assert.throws(() => decodeHttp('data: {"id":8}\n\n', 'text/event-stream', 7));
  assert.deepEqual(decodeTool({ structuredContent: { count: 1 } }), { count: 1 });
  assert.deepEqual(decodeTool({ content: [{ type: 'text', text: '{"count":1}' }] }), { count: 1 });
  assert.throws(() => decodeTool({ isError: true, content: [{ type: 'text', text: 'expected failure' }] }));
  const state = { current_tab: 'tab', elements: [
    { element_id: 'button', role: 'button', name: 'Increment counter' },
    { element_id: 'status', role: 'status', name: 'Counter' },
  ] };
  assert.deepEqual(references(state), { tab_id: 'tab', element_id: 'button', counter_id: 'status' });
  assert.throws(() => references({ ...state, current_tab: null }));
  const messages = [];
  const mcp = Object.assign(Object.create(Mcp.prototype), {
    child: { startError: null, stdin: { write: message => { messages.push(JSON.parse(message)); } } },
    transport: 'stdio', nextId: 0, calls: 0, pending: new Map(), diagnostics: '',
  });
  const action = mcp.startTool('click_element', { element_id: 'test' });
  const cancelled = action.promise.catch(error => error.message);
  assert.equal(action.id, 1);
  assert.equal(mcp.pending.size, 1);
  await mcp.cancel(action);
  assert.equal(mcp.pending.size, 0, 'Cancellation must remove the pending stdio response and clear its timer');
  assert((await cancelled).includes('cancelled response'));
  assert.equal(messages[1].method, 'notifications/cancelled');
  assert.equal(messages[1].params.requestId, action.id);
  const html = await readFile(join(root, 'tests/fixtures/browser/index.html'), 'utf8');
  assert(html.includes('<meta name="kmm-evaluation" content="1">'));
  const nodes = new Map();
  class FixtureNode {
    constructor(id) { this.id = id; this.listeners = new Map(); this.attributes = new Map(); this.style = {}; this.classList = { toggle() {} }; }
    addEventListener(type, listener) { this.listeners.set(type, listener); }
    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    cloneNode() { const node = new FixtureNode(this.id); node.attributes = new Map(this.attributes); return node; }
    replaceWith(replacement) { nodes.set(this.id, replacement); }
    prepend(node) { nodes.set(node.id, node); }
    remove() { nodes.delete(this.id); }
  }
  for (const id of ['arena', 'counter', 'overlay', 'scenario', 'increment']) nodes.set(id, new FixtureNode(id));
  const timers = new Map();
  let timerId = 0;
  const window = {};
  runInNewContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], {
    window,
    document: { querySelector: selector => nodes.get(selector.slice(1)), addEventListener() {} },
    setTimeout: callback => { timers.set(++timerId, callback); return timerId; },
    clearTimeout: id => timers.delete(id),
    innerWidth: 1000, innerHeight: 700, devicePixelRatio: 1.25,
  });
  const fixture = window.kmmEval;
  const activate = () => nodes.get('increment').listeners.get('click')();
  fixture.reset(); activate();
  assert.equal(fixture.snapshot().count, 1);
  assert.equal(fixture.snapshot().clicks, 1);
  fixture.configure({ suppressResult: true }); activate();
  assert.equal(fixture.snapshot().count, 1);
  assert.equal(fixture.snapshot().clicks, 2);
  fixture.reset(); fixture.configure({ delayMs: 10 }); activate();
  assert.equal(fixture.snapshot().count, 0);
  for (const timer of timers.values()) timer();
  assert.equal(fixture.snapshot().count, 1);
  fixture.reset(); fixture.configure({ shiftOnHover: true });
  nodes.get('increment').listeners.get('pointerenter')();
  assert.equal(nodes.get('increment').style.left, '390px');
  fixture.replaceButton(); activate();
  assert.equal(fixture.snapshot().clicks, 1);
  fixture.removeButton(); fixture.reset(); activate();
  assert.equal(fixture.snapshot().count, 1);
  fixture.configure({ transparentAncestor: true, differentAccessibleName: true });
  assert.equal(nodes.get('arena').style.opacity, '0');
  assert.equal(nodes.get('increment').getAttribute('aria-label'), 'Commit');
  fixture.reset();
  assert.equal(nodes.get('arena').style.opacity, '1');
  assert.equal(nodes.get('increment').getAttribute('aria-label'), null);
  console.log('Browser evaluation runner self-checks passed (no browser or mouse input).');
}

try {
  const config = options(process.argv.slice(2));
  if (config.help) console.log(help);
  else if (config.selfTest) await selfTest();
  else await run(config);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
