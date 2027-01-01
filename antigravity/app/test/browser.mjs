// Drives an installed Chrome or Edge over its debugging port, without packages.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export function findBrowser() {
  if (process.env.LIGHT_QWEN_BROWSER) return process.env.LIGHT_QWEN_BROWSER;
  const candidates = [];
  if (process.platform === 'win32') {
    for (const name of ['ProgramFiles', 'ProgramFiles(x86)', 'LOCALAPPDATA']) {
      const root = process.env[name];
      if (!root) continue;
      candidates.push(
        path.join(root, 'Google', 'Chrome', 'Application', 'chrome.exe'),
        path.join(root, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      );
    }
  } else if (process.platform === 'darwin') {
    for (const name of ['Google Chrome', 'Microsoft Edge', 'Chromium']) {
      candidates.push(`/Applications/${name}.app/Contents/MacOS/${name}`);
    }
  } else {
    for (const dir of (process.env.PATH ?? '').split(':').filter(Boolean)) {
      for (const name of ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'microsoft-edge']) {
        candidates.push(path.join(dir, name));
      }
    }
  }
  return candidates.find((file) => existsSync(file)) ?? null;
}

export async function until(check, what, limitMs = 40_000) {
  const end = Date.now() + limitMs;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw new Error(`Timed out waiting for ${what}`);
    await sleep(40);
  }
}

/** `profile` must be an empty folder, so that no real browser profile is used. */
export async function openPage(executable, profile, url) {
  const child = spawn(executable, [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    '--window-size=1280,860',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    '--disable-background-networking',
    '--disable-sync',
    'about:blank',
  ], { stdio: 'ignore' });
  const exited = new Promise((done) => child.once('exit', done));
  child.once('error', () => {});

  let socket;
  const close = async () => {
    try {
      await send('Browser.close');
    } catch {
      child.kill();
    }
    await Promise.race([exited, sleep(5000).then(() => child.kill())]);
  };
  let nextId = 0;
  const waiting = new Map();
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      if (socket?.readyState !== WebSocket.OPEN) return reject(new Error('The browser is closed'));
      const id = ++nextId;
      waiting.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });

  try {
    const portFile = path.join(profile, 'DevToolsActivePort');
    const port = await until(async () => {
      if (child.exitCode !== null) throw new Error(`The browser exited with code ${child.exitCode}`);
      return Number((await readFile(portFile, 'utf8').catch(() => '')).split('\n')[0]);
    }, 'the browser to start', 30_000);
    const page = await until(async () => {
      const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      return list.find((target) => target.type === 'page');
    }, 'a browser tab');
    socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      socket.onopen = resolve;
      socket.onerror = () => reject(new Error('Could not connect to the browser'));
    });
  } catch (e) {
    await close();
    throw e;
  }

  const problems = [];
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.method === 'Runtime.exceptionThrown') {
      const details = message.params.exceptionDetails;
      problems.push(details.exception?.description ?? details.text);
    }
    const call = waiting.get(message.id);
    if (!call) return;
    waiting.delete(message.id);
    if (message.error) call.reject(new Error(message.error.message));
    else call.resolve(message.result);
  };
  socket.onclose = () => {
    for (const { reject } of waiting.values()) reject(new Error('The browser is closed'));
    waiting.clear();
  };
  await send('Runtime.enable');
  await send('Page.enable');
  await send('Page.navigate', { url });

  /** Run a function in the page. Its first argument is the document of the app. */
  async function run(fn, ...args) {
    const { result, exceptionDetails } = await send('Runtime.evaluate', {
      expression: `(${fn})(document.querySelector('iframe').contentDocument, ...${JSON.stringify(args)})`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }
  const exists = (selector) => run((doc, s) => Boolean(doc.querySelector(s)), selector);
  const shown = (selector) => until(() => exists(selector), selector);
  const mouse = (type, { x, y }, clickCount = 1) =>
    send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount });
  /** Centre of an element. The frame fills the window, so no offset is needed. */
  async function locate(selector) {
    await shown(selector);
    return run((doc, s) => {
      const el = doc.querySelector(s);
      el.scrollIntoView({ block: 'nearest' });
      const box = el.getBoundingClientRect();
      return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
    }, selector);
  }
  return {
    problems,
    run,
    shown,
    mouse,
    locate,
    close,
    async click(selector) {
      const at = await locate(selector);
      await mouse('mousePressed', at);
      await mouse('mouseReleased', at);
    },
    /** Replace the content of a field the way a person would. */
    async type(selector, text) {
      await this.click(selector);
      await run((doc, s) => doc.querySelector(s).select(), selector);
      await send('Input.insertText', { text });
    },
    async press(key) {
      const event = { key, code: key, windowsVirtualKeyCode: key === 'Enter' ? 13 : 27 };
      await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...event });
      await send('Input.dispatchKeyEvent', { type: 'keyUp', ...event });
    },
    async screenshot() {
      return Buffer.from((await send('Page.captureScreenshot')).data, 'base64');
    },
  };
}
