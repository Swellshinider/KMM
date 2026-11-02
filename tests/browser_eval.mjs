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
import { deflateSync, inflateSync } from 'node:zlib';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const timeoutMs = 15000;
const sleep = ms => new Promise(resolveSleep => setTimeout(resolveSleep, ms));
const help = `Opt-in KMM browser evaluation (Windows, Node 24+, desktop required).

  node tests/browser_eval.mjs --browser chrome --transport both
  node tests/browser_eval.mjs --browser edge --transport http --binary target/release/kernel-mouse-move.exe
  node tests/browser_eval.mjs --self-test

Opens a disposable browser and scratch window on the primary monitor, or at
--window-position X,Y (desktop pixels, may be negative) to test another monitor;
add --window-size W,H (default 1100,800) if the window must fit a smaller one.
Discovers and activates its own windows; no prepared focus is required.
Ctrl+Alt+F9 stops KMM input. No personal browser profile is opened.
Profiles and JSONL reports remain under target/browser-eval/.
--browser is chrome (default) or edge; --transport is stdio, http, or both (default).
Each transport gets a fresh browser profile, scratch window, and report.
`;

function options(args) {
  const parsed = { browser: 'chrome', transport: 'both', binary: join(root, 'target/debug/kernel-mouse-move.exe'), 'window-position': '40,40', 'window-size': '1100,800' };
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === '--help' || arg === '-h') return { help: true };
    if (arg === '--self-test') return { selfTest: true };
    if (!['--browser', '--transport', '--binary', '--window-position', '--window-size'].includes(arg) || !args[index + 1]) throw new Error(`Invalid argument: ${arg}`);
    parsed[arg.slice(2)] = args[++index];
  }
  assert(['chrome', 'edge'].includes(parsed.browser), '--browser must be chrome or edge');
  assert(['stdio', 'http', 'both'].includes(parsed.transport), '--transport must be stdio, http, or both');
  assert(/^-?\d+,-?\d+$/.test(parsed['window-position']), '--window-position must be X,Y integers');
  assert(/^\d+,\d+$/.test(parsed['window-size']), '--window-size must be W,H integers');
  parsed.binary = resolve(root, parsed.binary);
  return parsed;
}

function decodeTool(result) {
  assert(!result.isError, `MCP tool failed: ${result.content?.find(item => item.type === 'text')?.text || 'no diagnostic'}`);
  if (result.structuredContent !== undefined) return result.structuredContent;
  return JSON.parse(result.content.find(item => item.type === 'text').text);
}

function decodeCapture(result, windowId) {
  const metadata = decodeTool(result);
  assert.equal(metadata.window_id, windowId);
  const image = result.content.find(item => item.type === 'image');
  assert.equal(image?.mimeType, 'image/png');
  const png = Buffer.from(image.data, 'base64');
  assert(png.length <= 2 * 1024 * 1024, 'Capture exceeds its PNG limit');
  assert.deepEqual(png.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
  assert.equal(png.readUInt32BE(16), metadata.width);
  assert.equal(png.readUInt32BE(20), metadata.height);
  assert(Math.max(metadata.width, metadata.height) <= 1600);
  assert(metadata.width > 0 && metadata.height > 0);
  assert.equal(metadata.scale_x, metadata.crop.width / metadata.width);
  assert.equal(metadata.scale_y, metadata.crop.height / metadata.height);
  assert(metadata.captured_at_unix_ms > 0 && metadata.frame_system_relative_100ns > 0);
  const chunks = [];
  for (let offset = 8; offset < png.length;) {
    assert(offset + 12 <= png.length, 'Truncated PNG chunk');
    const length = png.readUInt32BE(offset);
    assert(offset + length + 12 <= png.length, 'Invalid PNG chunk length');
    if (png.toString('ascii', offset + 4, offset + 8) === 'IDAT') chunks.push(png.subarray(offset + 8, offset + 8 + length));
    offset += length + 12;
  }
  return { metadata, png, scanlines: inflateSync(Buffer.concat(chunks)) };
}

function ownedWindow(listed, pid) {
  const matches = listed.windows.filter(window => window.pid === pid);
  assert.equal(matches.length, 1, `Expected one eligible window in owned process ${pid}`);
  return matches[0];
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

async function scratchWindow(directory) {
  const mailboxDirectory = await mkdtemp(join(directory, 'scratch-'));
  const mailbox = join(mailboxDirectory, 'command.json');
  const script = `
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = New-Object Windows.Forms.Form
$form.Text = 'KMM disposable scratch'
$form.StartPosition = 'Manual'
$form.Bounds = New-Object Drawing.Rectangle(40, 40, 600, 400)
$form.BackColor = [Drawing.Color]::Magenta
$form.FormBorderStyle = 'None'
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 30
$script:lastCommand = 0
$timer.Add_Tick({
  if (-not [IO.File]::Exists($env:KMM_EVAL_SCRATCH_COMMAND_FILE)) { return }
  try { $command = [IO.File]::ReadAllText($env:KMM_EVAL_SCRATCH_COMMAND_FILE) | ConvertFrom-Json } catch { return }
  if ($command.id -le $script:lastCommand) { return }
  $script:lastCommand = $command.id
  switch ($command.action) {
    'show' { $form.TopMost = $false; $form.Show() }
    'cover' {
      $form.Bounds = New-Object Drawing.Rectangle($command.bounds.x, $command.bounds.y, $command.bounds.width, $command.bounds.height)
      $form.TopMost = $true
      $form.Show()
      $form.Activate()
    }
    'hide' { $form.TopMost = $false }
    'close' { $form.Close() }
    default { throw 'Unknown scratch command' }
  }
  [Console]::WriteLine((@{ id = $command.id; done = $true } | ConvertTo-Json -Compress))
})
$form.Add_Shown({ [Console]::WriteLine((@{ ready = $true; pid = $PID } | ConvertTo-Json -Compress)) })
$timer.Start()
try { [Windows.Forms.Application]::Run($form) } finally { $timer.Dispose(); $form.Dispose() }
`;
  const child = startProcess('powershell.exe', ['-NoLogo', '-NoProfile', '-NonInteractive', '-STA', '-Command', script], {
    env: { ...process.env, KMM_EVAL_SCRATCH_COMMAND_FILE: mailbox },
  });
  const responses = new Map();
  let ready = false;
  let diagnostics = '';
  child.stderr.on('data', bytes => { diagnostics = `${diagnostics}${bytes}`.slice(-1500); });
  const lines = createInterface({ input: child.stdout });
  lines.on('line', line => {
    const response = JSON.parse(line);
    if (response.ready) ready = response.pid;
    else responses.set(response.id, response);
  });
  let nextId = 0;
  let closed = false;
  const scratch = {
    child,
    pid: await until(() => {
      if (child.startError) throw child.startError;
      if (child.exitCode !== null) throw new Error(`Scratch window exited (${child.exitCode}): ${diagnostics}`);
      return ready;
    }, 'scratch window').catch(async error => { lines.close(); await terminate(child); throw error; }),
    async command(action, extra = {}) {
      const id = ++nextId;
      await writeFile(mailbox, JSON.stringify({ id, action, ...extra }));
      await until(() => {
        if (child.exitCode !== null) throw new Error(`Scratch window exited (${child.exitCode}): ${diagnostics}`);
        return responses.has(id);
      }, `scratch ${action}`);
      responses.delete(id);
    },
    async close() {
      if (closed) return;
      closed = true;
      if (child.exitCode === null) await this.command('close').catch(() => {});
      lines.close();
      await terminate(child);
    },
  };
  return scratch;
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
    for (const name of ['get_mouse_position', 'move_mouse', 'click_mouse', 'scroll_mouse', 'observe_browser', 'click_element', 'list_windows', 'activate_window', 'capture_window', 'move_window_to_primary', 'select_tab', 'navigate', 'fill_field', 'scroll_element']) {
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

const fixturePages = { '/': 'index.html', '/actions.html': 'actions.html', '/next.html': 'next.html' };

async function fixtureServer() {
  const pages = new Map();
  for (const [path, file] of Object.entries(fixturePages)) pages.set(path, await readFile(join(root, 'tests/fixtures/browser', file)));
  const server = createServer((request, response) => {
    const html = pages.get(request.url);
    if (!html) { response.writeHead(404); response.end(); return; }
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
  assert.equal(typeof state.window_id, 'string', 'observe_browser must identify window_id');
  const target = state.elements.find(element => element.role === 'button' && element.name === 'Increment counter');
  const counter = state.elements.find(element => element.role === 'status' && element.name === 'Counter');
  assert(target && counter, 'Observation must include the labelled button and status region');
  return { window_id: state.window_id, tab_id: state.current_tab, element_id: target.element_id, counter_id: counter.element_id };
}

async function runSuite(mcp, fixture, transport, report, desktop) {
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
    window_id: ref.window_id, tab_id: ref.tab_id, element_id: ref.element_id, expect: { element_id: ref.counter_id, text },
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

  let selected;
  let scratch;
  await trial('discover owned windows and activate browser from another application', async () => {
    const listed = await mcp.tool('list_windows');
    selected = ownedWindow(listed, desktop.browserPid);
    scratch = ownedWindow(listed, desktop.scratch.pid);
    assert(selected.single_monitor, 'Owned browser must lie wholly on one display; check --window-position');
    assert.equal((await mcp.tool('activate_window', { window_id: scratch.window_id })).foreground, true);
    assert.equal(ownedWindow(await mcp.tool('list_windows'), desktop.scratch.pid).foreground, true);
    const activated = await mcp.tool('activate_window', { window_id: selected.window_id });
    assert.equal(activated.window_id, selected.window_id);
    assert.equal(activated.foreground, true);
    assert.equal(references(await mcp.tool('observe_browser')).window_id, selected.window_id);
    return { window_id: selected.window_id, activated: true };
  });
  await trial('native window screenshot and bounded region metadata', async () => {
    const full = decodeCapture(await mcp.request('tools/call', { name: 'capture_window', arguments: { window_id: selected.window_id } }), selected.window_id);
    await writeFile(join(desktop.directory, `${transport}-window.png`), full.png);
    const region = { x: 30, y: 160, width: 64, height: 64 };
    const crop = decodeCapture(await mcp.request('tools/call', { name: 'capture_window', arguments: { window_id: selected.window_id, region } }), selected.window_id);
    assert.deepEqual(crop.metadata.crop, region);
    assert.equal(crop.metadata.desktop_x, selected.bounds.x + region.x);
    assert.equal(crop.metadata.desktop_y, selected.bounds.y + region.y);
    assert.equal(crop.metadata.width, region.width);
    assert.equal(crop.metadata.height, region.height);
    return { png_bytes: full.png.length, width: full.metadata.width, height: full.metadata.height, crop: crop.metadata };
  });
  await trial('covered capture retains target pixels without changing focus', async () => {
    const region = { x: 30, y: 160, width: 64, height: 64 };
    const capture = async windowId => decodeCapture(await mcp.request('tools/call', { name: 'capture_window', arguments: { window_id: windowId, region } }), windowId);
    const before = await capture(selected.window_id);
    await desktop.scratch.command('cover', { bounds: selected.bounds });
    try {
      await mcp.tool('activate_window', { window_id: scratch.window_id });
      const covered = await capture(selected.window_id);
      const cover = await capture(scratch.window_id);
      assert.deepEqual(covered.scanlines, before.scanlines, 'Covered target crop must retain its own pixels');
      assert.notDeepEqual(covered.scanlines, cover.scanlines, 'Capture must not substitute covering-window pixels');
      assert.equal(ownedWindow(await mcp.tool('list_windows'), desktop.scratch.pid).foreground, true);
      await writeFile(join(desktop.directory, `${transport}-covered-crop.png`), covered.png);
      return { foreground_unchanged: true, retained_target_pixels: true };
    } finally {
      await desktop.scratch.command('show');
      await mcp.tool('activate_window', { window_id: selected.window_id });
    }
  });
  await trial('minimized capture refuses and activation restores exact target', async () => {
    await desktop.browser.call('Browser.setWindowBounds', { windowId: desktop.browserWindowId, bounds: { windowState: 'minimized' } });
    await until(async () => ownedWindow(await mcp.tool('list_windows'), desktop.browserPid).minimized, 'minimized browser');
    const refused = await mcp.request('tools/call', { name: 'capture_window', arguments: { window_id: selected.window_id } });
    assert.equal(refused.isError, true);
    const restored = await mcp.tool('activate_window', { window_id: selected.window_id });
    assert.equal(restored.minimized, false);
    assert.equal(restored.foreground, true);
    return { minimized_capture_refused: true, restored: true };
  });
  await trial('wrong window binding and lost foreground refuse browser pressure', async () => {
    await setup();
    const ref = references(await mcp.tool('observe_browser'));
    await assertNoClick(await click({ ...ref, window_id: scratch.window_id }));
    await desktop.scratch.command('show');
    try {
      await mcp.tool('activate_window', { window_id: scratch.window_id });
      await assertNoClick(await click(ref));
      return { wrong_window_refused: true, lost_foreground_refused: true };
    } finally {
      await desktop.scratch.command('show');
      await mcp.tool('activate_window', { window_id: selected.window_id });
    }
  });
  await trial('closed window reference is rejected', async () => {
    await desktop.scratch.close();
    for (const name of ['activate_window', 'capture_window']) {
      const result = await mcp.request('tools/call', { name, arguments: { window_id: scratch.window_id } });
      assert.equal(result.isError, true, `${name} must reject a destroyed target`);
    }
    return { stale_reference_rejected: true };
  });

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
      window_id: ref.window_id, tab_id: ref.tab_id, element_id: ref.element_id, expect: { element_id: ref.counter_id, text: 'Count: 1' },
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

  // Tabs, navigation, field entry and scrolling run in a second tab so the first tab keeps the click fixture.
  const find = (state, role, name) => {
    const element = state.elements.find(item => item.role === role && item.name === name);
    assert(element, `Observation must include ${role} "${name}"`);
    return element;
  };
  const noInput = (result, label) => {
    assert.equal(result.command, 'not_sent', label);
    assert.equal(result.result, 'unconfirmed', label);
  };
  const openTab = async path => {
    const { targetId } = await desktop.browser.call('Target.createTarget', { url: `${desktop.baseUrl}${path}` });
    const page = await Cdp.connect(`ws://127.0.0.1:${desktop.port}/devtools/page/${targetId}`);
    await until(async () => { try { return await page.evaluate('document.readyState === "complete"'); } catch { return false; } }, 'new tab');
    return { id: targetId, page };
  };
  const observeTab = id => until(async () => {
    try {
      const state = await mcp.tool('observe_browser');
      return state.current_tab === id ? state : null;
    } catch { return null; }
  }, 'focused tab');
  const select = (state, id) => mcp.tool('select_tab', { window_id: state.window_id, tab_id: id });
  const actionsPage = () => tabB.page.evaluate('window.kmmActions.snapshot()');
  let tabB;
  let firstTab;
  await mcp.tool('activate_window', { window_id: selected.window_id });
  await trial('tab selection reaches another tab and an already current tab sends nothing', async () => {
    tabB = await openTab('next.html');
    const state = await observeTab(tabB.id);
    assert.equal(state.tabs.length, 2);
    firstTab = state.tabs.find(tab => tab.tab_id !== tabB.id).tab_id;
    noInput(await select(state, 'no-such-tab'), 'unknown tab');
    const same = await select(state, tabB.id);
    assert.equal(same.command, 'not_sent');
    assert.equal(same.result, 'confirmed');
    const back = await select(state, firstTab);
    assert.equal(back.result, 'confirmed');
    assert.equal(back.command, 'sent');
    assert.equal(back.current_tab, firstTab);
    assert.equal((await mcp.tool('observe_browser')).current_tab, firstTab);
    const forth = await select(state, tabB.id);
    assert.equal(forth.result, 'confirmed');
    assert.equal((await mcp.tool('observe_browser')).current_tab, tabB.id);
    return { back, forth };
  });
  await trial('navigation requires the current tab and an http(s) address', async () => {
    const state = await observeTab(tabB.id);
    assert.equal((await select(state, firstTab)).result, 'confirmed');
    noInput(await mcp.tool('navigate', { window_id: state.window_id, tab_id: tabB.id, url: `${desktop.baseUrl}actions.html` }), 'tab not current');
    assert.equal((await select(state, tabB.id)).result, 'confirmed');
    const refused = ['javascript:alert(1)', 'file:///C:/Windows/win.ini', 'data:text/html,hi', 'chrome://settings', 'http://exa mple.com/', 'https://', 'about:blank'];
    for (const url of refused) {
      noInput(await mcp.tool('navigate', { window_id: state.window_id, tab_id: tabB.id, url }), url);
    }
    const after = await observeTab(tabB.id);
    assert.equal(after.document_id, state.document_id, 'Refused navigation must not change the document');
    return { refused: refused.length };
  });
  await trial('navigation loads a new document and expires earlier references', async () => {
    const before = await observeTab(tabB.id);
    const go = find(before, 'button', 'Go');
    const out = find(before, 'status', 'Result');
    const url = `${desktop.baseUrl}actions.html`;
    const result = await mcp.tool('navigate', { window_id: before.window_id, tab_id: tabB.id, url });
    assert.equal(result.command, 'sent');
    assert.equal(result.result, 'confirmed');
    assert.notEqual(result.document_id, before.document_id);
    assert.equal(result.current_tab, tabB.id);
    assert.equal(result.url, url);
    const stale = await mcp.tool('click_element', {
      window_id: before.window_id, tab_id: tabB.id, element_id: go.element_id, expect: { element_id: out.element_id, text: 'Done' },
    });
    noInput(stale, 'stale reference after navigation');
    assert.equal((await actionsPage()).events.filter(event => event.type === 'click').length, 0);
    return result;
  });
  await trial('field entry replaces text, reports no content, and refuses unsuitable targets', async () => {
    await tabB.page.evaluate('window.kmmActions.reset(); true');
    const state = await observeTab(tabB.id);
    const common = { window_id: state.window_id, tab_id: tabB.id };
    const name = find(state, 'textbox', 'Name');
    const secret = find(state, 'textbox', 'Secret');
    const fill = (field, text) => mcp.tool('fill_field', { ...common, element_id: field.element_id, text });
    const plain = 'Ada Lovelace';
    const first = await fill(name, plain);
    assert.equal(first.command, 'sent');
    assert.equal(first.event, 'received');
    assert.equal(first.result, 'confirmed');
    assert.equal(first.value_matches, true);
    assert.equal(first.length, plain.length);
    assert.equal((await actionsPage()).name, plain);
    const replaced = await fill(name, 'Grace');
    assert.equal(replaced.result, 'confirmed');
    assert.equal((await actionsPage()).name, 'Grace');
    const cleared = await fill(name, '');
    assert.equal(cleared.result, 'confirmed');
    assert.equal(cleared.length, 0);
    assert.equal((await actionsPage()).name, '');
    const password = 'hunter2 \u00e9\u4e16 secret';
    const entered = await fill(secret, password);
    assert.equal(entered.result, 'confirmed');
    assert.equal(entered.length, [...password].length);
    const page = await actionsPage();
    assert.equal(page.secret, password);
    assert(page.events.filter(event => event.type === 'input').every(event => event.isTrusted), 'Typed input must be trusted');
    const observed = JSON.stringify(await mcp.tool('observe_browser'));
    for (const text of [plain, 'Grace', password]) {
      assert(!observed.includes(text), 'Field content must not appear in observations');
    }
    assert(!JSON.stringify([first, replaced, cleared, entered]).includes(password), 'Entered text must not appear in results');
    const lockedBefore = (await actionsPage()).locked;
    noInput(await fill(find(state, 'textbox', 'Locked'), 'x'), 'read-only field');
    noInput(await fill(find(state, 'checkbox', 'Agree'), 'x'), 'checkbox');
    noInput(await fill(find(state, 'button', 'List action'), 'x'), 'button');
    noInput(await fill(name, 'line one\nline two'), 'control characters');
    noInput(await fill(name, 'x'.repeat(1001)), 'overlong text');
    assert.equal((await actionsPage()).locked, lockedBefore);
    return { first, replaced, cleared, entered: { ...entered, value_matches: entered.value_matches } };
  });
  await trial('scrolling moves a list or the page and refuses a limit or missing overflow', async () => {
    await tabB.page.evaluate('window.kmmActions.reset(); true');
    const state = await observeTab(tabB.id);
    const common = { window_id: state.window_id, tab_id: tabB.id };
    const item = find(state, 'button', 'List action');
    const scroll = args => mcp.tool('scroll_element', { ...common, ...args });
    const list = await scroll({ element_id: item.element_id, amount: 3 });
    assert.equal(list.command, 'sent');
    assert.equal(list.event, 'received');
    assert.equal(list.result, 'confirmed');
    assert(list.after.top > list.before.top);
    let page = await actionsPage();
    assert(Math.abs(page.listTop - list.after.top) < 0.01, 'Reported list offset must match the page');
    assert.equal(page.pageTop, 0, 'Scrolling the list must not scroll the page');
    const up = await scroll({ element_id: item.element_id, amount: -20 });
    assert.equal(up.result, 'confirmed');
    assert.equal(up.after.top, 0);
    noInput(await scroll({ element_id: item.element_id, amount: -1 }), 'list already at its start');
    noInput(await scroll({ element_id: item.element_id, amount: 1, axis: 'horizontal' }), 'no horizontal overflow');
    noInput(await scroll({ amount: 0 }), 'zero amount');
    const whole = await scroll({ amount: 10 });
    assert.equal(whole.result, 'confirmed');
    assert(whole.after.top > 0);
    page = await actionsPage();
    assert(Math.abs(page.pageTop - whole.after.top) < 0.01, 'Reported page offset must match the page');
    assert(page.events.filter(event => event.type === 'wheel').every(event => event.isTrusted), 'Wheel input must be trusted');
    noInput(await scroll({ amount: 1 }), 'page already at its end');
    return { list, whole };
  });
  await trial('combined flow: select tab, navigate, fill, scroll, then a verified click', async () => {
    let state = await observeTab(tabB.id);
    assert.equal((await select(state, firstTab)).result, 'confirmed');
    state = await observeTab(firstTab);
    assert.equal((await select(state, tabB.id)).result, 'confirmed');
    state = await observeTab(tabB.id);
    const staleName = find(state, 'textbox', 'Name');
    const next = await mcp.tool('navigate', { window_id: state.window_id, tab_id: tabB.id, url: `${desktop.baseUrl}next.html` });
    assert.equal(next.result, 'confirmed');
    const back = await mcp.tool('navigate', { window_id: state.window_id, tab_id: tabB.id, url: `${desktop.baseUrl}actions.html` });
    assert.equal(back.result, 'confirmed');
    await tabB.page.evaluate('window.kmmActions.reset(); true');
    noInput(await mcp.tool('fill_field', { window_id: state.window_id, tab_id: tabB.id, element_id: staleName.element_id, text: 'stale' }), 'stale field reference');
    state = await observeTab(tabB.id);
    const common = { window_id: state.window_id, tab_id: tabB.id };
    const filled = await mcp.tool('fill_field', { ...common, element_id: find(state, 'textbox', 'Name').element_id, text: 'Combined flow' });
    assert.equal(filled.result, 'confirmed');
    const scrolled = await mcp.tool('scroll_element', { ...common, amount: 10 });
    assert.equal(scrolled.result, 'confirmed');
    state = await observeTab(tabB.id);
    const result = await mcp.tool('click_element', {
      ...common, element_id: find(state, 'button', 'Press bottom button').element_id,
      expect: { element_id: find(state, 'status', 'Pressed').element_id, text: 'Pressed: 1' },
    });
    assert.equal(result.command, 'sent');
    assert.equal(result.event, 'received');
    assert.equal(result.result, 'confirmed');
    const page = await actionsPage();
    assert.equal(page.name, 'Combined flow');
    assert.equal(page.presses, 1);
    assert.equal(page.events.filter(event => event.type === 'click' && event.target === 'press').length, 1);
    return { filled: filled.result, scrolled: scrolled.result, clicked: result.result };
  });
  tabB.page.close();
  await desktop.browser.call('Target.closeTarget', { targetId: tabB.id });
  await observeTab(firstTab);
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
  let browser, fixture, browserCdp, mcp, scratch;
  try {
    console.log(`Opening disposable ${config.browser} and scratch windows; Ctrl+Alt+F9 stops KMM input.`);
    browser = startProcess(executable, [
      `--user-data-dir=${profile}`, '--remote-debugging-address=127.0.0.1', '--remote-debugging-port=0',
      '--no-first-run', '--no-default-browser-check', '--new-window', `--window-position=${config['window-position']}`, `--window-size=${config['window-size']}`, url,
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
    await until(async () => { try { return await fixture.evaluate('Boolean(window.kmmEval)'); } catch { return false; } }, 'fixture tab');
    const processes = await browserCdp.call('SystemInfo.getProcessInfo');
    const browserProcesses = processes.processInfo.filter(process => process.type === 'browser');
    assert.equal(browserProcesses.length, 1, 'Dedicated CDP endpoint must identify one browser process');
    const browserPid = browserProcesses[0].id;
    assert(Number.isInteger(browserPid) && browserPid > 0);
    const targetId = new URL(pageEndpoint).pathname.split('/').at(-1);
    const { windowId: browserWindowId } = await browserCdp.call('Browser.getWindowForTarget', { targetId });
    const version = await browserCdp.call('Browser.getVersion');
    const viewport = await fixture.evaluate('({ width: innerWidth, height: innerHeight, dpr: devicePixelRatio })');
    await appendFile(report, `${JSON.stringify({ environment: true, browser: config.browser, browser_version: version.product, viewport })}\n`);
    const transport = config.transport;
    const args = ['--browser-cdp-port', String(port)];
    if (transport === 'http') args.push('--http', '--port', '0');
    mcp = new Mcp(startProcess(config.binary, args), transport);
    await mcp.initialize();
    scratch = await scratchWindow(directory);
    const passed = await runSuite(mcp, fixture, transport, report, { scratch, browser: browserCdp, browserPid, browserWindowId, directory, baseUrl: url, port });
    await scratch.close();
    scratch = null;
    await mcp.close();
    mcp = null;
    const skipped = ['other Windows display scales', 'page zoom 125%', 'forced activation denial', 'focus loss during pressure', 'secondary-monitor refusal', 'cancellation after pressure', 'global hotkey', 'protected/unavailable capture', 'address-bar autocomplete variants', 'IME text entry', 'cancellation during typing'];
    if (transport !== 'http') skipped.push('HTTP session deletion during movement');
    await appendFile(report, `${JSON.stringify({ summary: true, passed, browser: config.browser, transports: [transport], skipped })}\n`);
    console.log(`${passed} checks passed. Report: ${report}`);
    console.log(`Not checked by this runner: ${skipped.join('; ')}.`);
    console.log('isTrusted is recorded as an observation; it does not prove human origin.');
  } finally {
    if (scratch) await scratch.close();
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
  assert.equal(options(['--window-position', '-1900,20'])['window-position'], '-1900,20');
  assert.throws(() => options(['--window-position', '10']));
  assert.throws(() => options(['--browser']));
  const reply = { jsonrpc: '2.0', id: 7, result: { value: true } };
  assert.deepEqual(decodeHttp(JSON.stringify(reply), 'application/json', 7), reply);
  assert.deepEqual(decodeHttp(`event: message\r\ndata: ${JSON.stringify({ jsonrpc: '2.0', method: 'notification' })}\r\n\r\ndata: ${JSON.stringify(reply)}\r\n\r\n`, 'text/event-stream', 7), reply);
  assert.throws(() => decodeHttp('data: {"id":8}\n\n', 'text/event-stream', 7));
  assert.deepEqual(decodeTool({ structuredContent: { count: 1 } }), { count: 1 });
  assert.deepEqual(decodeTool({ content: [{ type: 'text', text: '{"count":1}' }] }), { count: 1 });
  assert.throws(() => decodeTool({ isError: true, content: [{ type: 'text', text: 'expected failure' }] }));
  const state = { window_id: 'window', current_tab: 'tab', elements: [
    { element_id: 'button', role: 'button', name: 'Increment counter' },
    { element_id: 'status', role: 'status', name: 'Counter' },
  ] };
  assert.deepEqual(references(state), { window_id: 'window', tab_id: 'tab', element_id: 'button', counter_id: 'status' });
  assert.throws(() => references({ ...state, current_tab: null }));
  assert.throws(() => references({ ...state, window_id: null }));
  assert.equal(ownedWindow({ windows: [{ pid: 4, window_id: 'owned' }, { pid: 5, window_id: 'other' }] }, 4).window_id, 'owned');
  assert.throws(() => ownedWindow({ windows: [] }, 4));
  assert.throws(() => ownedWindow({ windows: [{ pid: 4 }, { pid: 4 }] }, 4));
  const chunk = (type, bytes) => {
    const result = Buffer.alloc(bytes.length + 12);
    result.writeUInt32BE(bytes.length);
    result.write(type, 4, 'ascii');
    bytes.copy(result, 8);
    return result;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(1, 0); header.writeUInt32BE(1, 4);
  header[8] = 8; header[9] = 6;
  const scanline = Buffer.from([0, 255, 0, 255, 255]);
  const png = Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), chunk('IDAT', deflateSync(scanline)), chunk('IEND', Buffer.alloc(0))]);
  const capture = { structuredContent: { window_id: 'window', width: 1, height: 1, crop: { x: 0, y: 0, width: 1, height: 1 }, scale_x: 1, scale_y: 1, captured_at_unix_ms: 1, frame_system_relative_100ns: 1 }, content: [{ type: 'image', mimeType: 'image/png', data: png.toString('base64') }] };
  assert.deepEqual(decodeCapture(capture, 'window').scanlines, scanline);
  assert.throws(() => decodeCapture(capture, 'wrong-window'));
  assert.throws(() => decodeCapture({ ...capture, structuredContent: { ...capture.structuredContent, width: 2 } }, 'window'));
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
  for (const [path, file] of Object.entries(fixturePages)) {
    const page = await readFile(join(root, 'tests/fixtures/browser', file), 'utf8');
    assert(page.includes('<meta name="kmm-evaluation" content="1">'), `${path} must carry the evaluation marker`);
    assert(!/<script[^>]+src=|https?:\/\/(?!127\.0\.0\.1)/.test(page.replace(/<meta[^>]*>/g, '')), `${path} must make no external requests`);
  }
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
  else {
    const transports = config.transport === 'both' ? ['stdio', 'http'] : [config.transport];
    for (const transport of transports) await run({ ...config, transport });
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
