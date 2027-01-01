// Stands in for an MCP Apps host: starts the real server, shows the page it
// serves in a frame and passes tool calls on.
import { spawn } from 'node:child_process';
import { existsSync, statSync } from 'node:fs';
import { createServer } from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const REPO = path.resolve(ROOT, '..', '..');
const APP_URI = 'ui://light-qwen-cloud/app.html';

export function findServer() {
  if (process.env.LIGHT_QWEN_MCP_BIN) return process.env.LIGHT_QWEN_MCP_BIN;
  const target = process.env.CARGO_TARGET_DIR || path.join(REPO, 'target');
  const name = process.platform === 'win32' ? 'light-qwen-mcp.exe' : 'light-qwen-mcp';
  const built = ['debug', 'release'].map((dir) => path.join(target, dir, name)).filter((file) => existsSync(file));
  built.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  if (!built.length) throw new Error('light-qwen-mcp is missing. Run: cargo build --locked --bin light-qwen-mcp');
  return built[0];
}

const listen = (server) =>
  new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve(server.address().port));
  });

function startMcp(dataDir, home, deadEnd) {
  // A short list instead of the caller's environment: a plan key set there
  // must never reach the server under test.
  const env = {
    LIGHT_QWEN_APP_HTML: path.join(ROOT, 'dist', 'app.html'),
    // Should a request ever start, it ends here and not at the service.
    HTTPS_PROXY: `http://127.0.0.1:${deadEnd}`,
  };
  for (const name of ['PATH', 'SYSTEMROOT', 'WINDIR', 'COMSPEC', 'TEMP', 'TMP', 'TMPDIR']) {
    if (process.env[name]) env[name] = process.env[name];
  }
  for (const name of ['HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME']) {
    env[name] = home;
  }
  const child = spawn(findServer(), [`--data-dir=${dataDir}`], {
    cwd: home,
    env,
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const exited = new Promise((done) => child.once('exit', done));
  let nextId = 0;
  const waiting = new Map();
  const open = new Set();
  createInterface({ input: child.stdout }).on('line', (line) => {
    const reply = JSON.parse(line);
    waiting.get(reply.id)?.(reply);
    waiting.delete(reply.id);
  });
  const fail = (error) => {
    for (const done of waiting.values()) done({ error: { message: String(error) } });
    waiting.clear();
  };
  child.once('error', fail);
  child.once('exit', (code) => fail(`light-qwen-mcp exited with ${code}`));
  return {
    /** Requests without an answer yet, for the message of a failed wait. */
    unanswered: () => [...open].map(({ what, from }) => `${what} for ${Date.now() - from} ms`),
    async request(method, params = {}) {
      const id = ++nextId;
      const reply = new Promise((resolve) => waiting.set(id, resolve));
      const call = { what: params.arguments?.action ?? method, from: Date.now() };
      open.add(call);
      reply.then(() => open.delete(call));
      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
      const { result, error } = await reply;
      if (error) throw new Error(`${method}: ${error.message}`);
      return result;
    },
    async close() {
      child.stdin.end();
      const timer = setTimeout(() => child.kill(), 5000);
      await exited;
      clearTimeout(timer);
    },
  };
}

const PAGE = `<!doctype html><meta charset="utf-8"><style>html,body{margin:0;height:100%}iframe{display:block;border:0;width:100%;height:100%}</style>
<script>
addEventListener('message', async ({ data, source }) => {
  if (source !== document.querySelector('iframe').contentWindow || data?.id === undefined || !data.method) return;
  const reply = (body) => source.postMessage({ jsonrpc: '2.0', id: data.id, ...body }, '*');
  if (data.method === 'ui/initialize' && window.refuseOnce) {
    window.refuseOnce = false;
    reply({ error: { code: -32000, message: 'The host is not ready' } });
  } else if (data.method === 'ui/initialize') {
    reply({ result: {
      protocolVersion: data.params.protocolVersion,
      hostInfo: { name: 'test-host', version: '1' },
      hostCapabilities: { serverTools: {} },
      hostContext: { theme: 'light' },
    } });
  } else if (data.method === 'tools/call') {
    const answer = await fetch('/call', { method: 'POST', body: JSON.stringify(data.params) });
    const body = await answer.json();
    reply(answer.ok ? { result: body } : { error: { code: -32000, message: body } });
  } else {
    reply({ error: { code: -32601, message: 'Not part of this test host' } });
  }
});
</script>
<iframe src="/app"></iframe>`;

/**
 * `answers` maps panel actions to functions that reply in place of the server.
 * `view.edit` changes each snapshot on its way to the page, which is how the
 * tests show a running turn without asking a model for one.
 */
export async function startHost(dataDir, home) {
  const deadEnd = net.createServer((socket) => socket.destroy());
  const mcp = startMcp(dataDir, home, await listen(deadEnd));
  await mcp.request('initialize', { protocolVersion: '2025-11-25', capabilities: {} });
  const html = (await mcp.request('resources/read', { uri: APP_URI })).contents[0].text;
  const token = /<html [^>]*data-panel-token="([0-9a-f]{32})"/.exec(html)?.[1];
  const calls = [];
  const answers = {};
  const view = { edit: null, step: 0 };

  async function forward({ name, arguments: args }) {
    calls.push(args);
    const own = await answers[args.action]?.(args);
    if (own) return { content: [], structuredContent: own };
    if (!view.edit || args.action !== 'state') return mcp.request('tools/call', { name, arguments: args });
    // Another instance name: the page ignores older revisions of the same one.
    const version = `view-${view.step}`;
    if (args.ifVersion === version) return { content: [], structuredContent: { ok: true, unchanged: true } };
    const result = await mcp.request('tools/call', { name, arguments: { ...args, ifVersion: undefined } });
    const { snapshot } = result.structuredContent;
    view.edit(snapshot);
    Object.assign(snapshot, { version, revision: view.step });
    return result;
  }
  const web = createServer((request, response) => {
    if (request.url !== '/call') {
      response.setHeader('content-type', 'text/html; charset=utf-8');
      response.end(request.url === '/app' ? html : PAGE);
      return;
    }
    const body = [];
    request.on('data', (chunk) => body.push(chunk));
    request.on('end', async () => {
      const result = await forward(JSON.parse(Buffer.concat(body).toString('utf8'))).catch((e) => {
        response.statusCode = 500;
        return String(e);
      });
      response.end(JSON.stringify(result));
    });
  });
  const port = await listen(web);
  return {
    url: `http://127.0.0.1:${port}/`,
    html,
    token,
    calls,
    answers,
    view,
    unanswered: mcp.unanswered,
    /** What the main chat does. */
    tool: (name, args = {}) => mcp.request('tools/call', { name, arguments: args }),
    /** What the panel does, without the page. */
    panel: async (args) =>
      (await mcp.request('tools/call', { name: 'qwen_panel_rpc', arguments: { ...args, panelToken: token } }))
        .structuredContent,
    async close() {
      web.closeAllConnections();
      web.close();
      deadEnd.close();
      await mcp.close();
    },
  };
}
