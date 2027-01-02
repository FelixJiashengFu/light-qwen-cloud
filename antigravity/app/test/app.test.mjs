// The panel in a real browser against the real server, offline and with
// temporary folders. Build the server first: cargo build --bin light-qwen-mcp
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';
import { build } from 'esbuild';
import { findBrowser, openPage, until } from './browser.mjs';
import { startHost } from './host.mjs';

const browser = findBrowser();
// Made up, and only ever seen by the offline test server.
const SAMPLE_KEY = 'sk-sp-test-only-value';
const QUESTION = 'ORIGINAL QUESTION TEXT\n第二行';
const DRAFT = '[data-input="draft"]';
const act = (name) => `[data-act="${name}"]`;

test('replies keep their meaning as Markdown', async () => {
  const built = await build({
    entryPoints: [fileURLToPath(new URL('../src/markdown.ts', import.meta.url))],
    bundle: true, write: false, format: 'esm',
  });
  const { renderMarkdown } = await import(
    `data:text/javascript;base64,${Buffer.from(built.outputFiles[0].contents).toString('base64')}`
  );
  const show = (source, blocks = []) => renderMarkdown(source, false, blocks);
  const plain = (html) => html.replace(/<[^>]*>/g, '');

  const blocks = [];
  const steps = show('1. 安装\n   ```sh\n   npm ci\n     npm test\n   ```\n\n2. 运行\n   - 细节\n3. 检查', blocks);
  assert.deepEqual([...steps.matchAll(/value="(\d+)"/g)].map((m) => m[1]), ['1', '2', '3']);
  assert.match(steps, /<li class="lqc-point lqc-deep">细节/);
  assert.deepEqual(blocks, ['npm ci\n  npm test']);

  const f3 = '```';
  for (const [source, code] of [
    [`${f3}python\ndef f():\n    ${f3}\n    area(2)\n    ${f3}\n${f3}\n结束`, `def f():\n    ${f3}\n    area(2)\n    ${f3}`],
    [`${f3}\`markdown\n${f3}sh\nmake\n${f3}\n${f3}\`\n结束`, `${f3}sh\nmake\n${f3}`],
    [`~~~~\na\n~~~~\n结束`, 'a'],
    [`${f3}python\ndef f():\n\t${f3}\n\tarea(2)\n${f3}\n结束`, `def f():\n\t${f3}\n\tarea(2)`],
    [`- 步骤\n\t${f3}sh\n\tmake\n\t${f3}\n结束`, 'make'],
  ]) {
    const found = [];
    assert.match(show(source, found), /结束/);
    assert.deepEqual(found, [code]);
  }
  const inline = [];
  show(`${f3}ls -la${f3}\n结束`, inline);
  assert.deepEqual(inline, []);

  assert.match(show('修改 **`src/main.rs`** 后再试'), /<strong><code[^>]*>src\/main\.rs<\/code><\/strong>/);
  assert.match(show('**先 `a*b` 后**，再 *看*'), /<strong>先 <code[^>]*>a\*b<\/code> 后<\/strong>，再 <em>看<\/em>/);
  for (const text of ['面积 = 2 * 3 * 4', 'E = a * b', '`<b>` 与 `**`']) {
    const html = show(text);
    assert.doesNotMatch(html, /<(em|strong|b)>/);
    assert.equal(plain(html).replace(/&lt;/g, '<').replace(/&gt;/g, '>'), text.replace(/`/g, ''));
  }
  assert.doesNotMatch(show('\u00000\u0000 `x` <img src=x>'), /<img|\u0000/);
});

test('panel app', {
  skip: browser ? false : 'Chrome or Edge was not found. Set LIGHT_QWEN_BROWSER to its full path.',
  timeout: 180_000,
}, async (t) => {
  const tmp = await realpath(await mkdtemp(path.join(os.tmpdir(), 'light-qwen-app-')));
  const dir = Object.fromEntries(
    ['data', 'home', 'profile', 'project', 'second'].map((name) => [name, path.join(tmp, name)]),
  );
  await mkdir(path.join(dir.data, 'sessions'), { recursive: true });
  for (const name of ['home', 'profile', 'project', path.join('second', 'inner')]) {
    await mkdir(path.join(tmp, name), { recursive: true });
  }
  const id = '11111111-2222-4333-8444-555555555555';
  const messages = [{ role: 'user', text: QUESTION, at: 1 }];
  for (let n = 1; n <= 30; n += 1) {
    // The separator once froze the page, and it splits lines for some readers.
    messages.push({ role: 'assistant', text: `# 回答 ${n}\u2028${'一段较长的说明文字。'.repeat(20)}`, at: n });
    messages.push({ role: 'user', text: `问题 ${n}`, at: n });
  }
  messages.push({ role: 'notice', text: '连接已中断，未自动重发。', at: 40 });
  await writeFile(path.join(dir.data, 'sessions', `${id}.json`), JSON.stringify({
    id, title: '保存的会话', project: dir.project, model: 'glm-5.4', updated: 40, pinned: false, messages, usage: { unreported: 2 },
  }));

  const host = await startHost(dir.data, dir.home);
  let page;
  t.after(async () => {
    await page?.close();
    await host.close();
    await rm(tmp, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 });
  });
  await host.tool('qwen_open', { workspace: dir.project });
  page = await openPage(browser, dir.profile, host.url);

  const value = (selector) => page.run((doc, s) => doc.querySelector(s)?.value, selector);
  const text = (selector) => page.run((doc, s) => doc.querySelector(s)?.textContent ?? '', selector);
  const scroll = () =>
    page.run((doc) => {
      const body = doc.querySelector('.lqc-body');
      return { top: Math.round(body.scrollTop), left: body.scrollHeight - body.scrollTop - body.clientHeight };
    });
  const state = async () => (await host.panel({ action: 'state' })).snapshot;
  const lastCall = (action) => host.calls.findLast((call) => call.action === action);
  const resume = async () => {
    await page.click(`.lqc-rail [data-key="${id}"] ${act('resume')}`);
    await page.shown('[data-key="m-0"]');
  };
  /** Show the next simulated state and wait until the page has drawn it. */
  const next = async () => {
    host.view.step += 1;
    await until(async () => (await text('.lqc-status-line')).includes(`步骤 ${host.view.step}`), `step ${host.view.step}`)
      .catch((error) => {
        throw new Error(`${error.message}; the server owes: ${host.unanswered().join(', ') || 'nothing'}`);
      });
  };

  await t.test('starts without a key and identifies itself with the page token', async () => {
    await page.shown('.lqc-shell');
    const overview = await page.run((doc) => doc.querySelector('.lqc-inspector-inline').getBoundingClientRect().width);
    assert.ok(overview > 200, 'a wide page shows the project overview');
    assert.match(host.token, /^[0-9a-f]{32}$/);
    assert.ok(!host.html.includes('__LQC_PANEL_TOKEN__'));
    assert.ok(host.calls.length > 0 && host.calls.every((call) => call.panelToken === host.token));
    const refused = await host.tool('qwen_panel_rpc', { action: 'state' });
    assert.equal(refused.isError, true);
    assert.equal(refused.structuredContent.snapshot, undefined);
    // Everything below may reach the server, because nothing can be sent.
    assert.equal((await state()).configured, false);
  });

  await t.test('opens a conversation at its end', async () => {
    await resume();
    const at = await scroll();
    assert.ok(at.top > 500 && at.left < 40, JSON.stringify(at));
  });

  await t.test('streaming keeps the place, opened reasoning and selected text', async () => {
    host.view.edit = (snapshot) => {
      const { step } = host.view;
      snapshot.busy = true;
      snapshot.status = `步骤 ${step}`;
      snapshot.messages.at(-1).text = '较早的提示';
      snapshot.messages.push({
        index: messages.length, role: 'assistant', at: 50,
        reasoning: '推理内容。\n'.repeat(step),
        text: `${'正在写的内容。\n\n'.repeat(step * 3)}第 ${step} 步`,
      });
    };
    await next();
    await next();
    assert.ok((await scroll()).left < 40, 'a reader at the end follows the reply');
    await page.click('.lqc-reasoning summary');
    await page.run((doc) => {
      doc.querySelector('.lqc-body').scrollTop = 300;
      const bubble = doc.querySelector('[data-key="m-0"] .lqc-bubble-user');
      doc.defaultView.getSelection().selectAllChildren(bubble);
      doc.defaultView.firstMessage = bubble;
    });
    for (let n = 0; n < 4; n += 1) await next();
    const after = await page.run((doc) => ({
      top: doc.querySelector('.lqc-body').scrollTop,
      open: doc.querySelector('.lqc-reasoning').open,
      reply: doc.querySelector('.lqc-msg-asst:last-of-type')?.textContent,
      selected: doc.defaultView.getSelection().toString(),
      same: doc.defaultView.firstMessage === doc.querySelector('[data-key="m-0"] .lqc-bubble-user'),
    }));
    assert.equal(after.top, 300);
    assert.equal(after.open, true);
    assert.match(after.reply, /第 6 步/);
    assert.equal(after.selected, QUESTION);
    assert.equal(after.same, true);
  });

  await t.test('the cursor stays where the user is typing', async () => {
    await page.type(DRAFT, '前面后面');
    await page.run((doc, s) => doc.querySelector(s).setSelectionRange(2, 2), DRAFT);
    await next();
    await next();
    const at = await page.run((doc, s) => {
      const box = doc.querySelector(s);
      return [box.value, box.selectionStart, box.selectionEnd, doc.activeElement === box];
    }, DRAFT);
    assert.deepEqual(at, ['前面后面', 2, 2, true]);
  });

  await t.test('a click that spans a redraw still stops the turn', async () => {
    host.answers.interrupt = () => ({ ok: true });
    const at = await page.locate(`.lqc-composer ${act('stop')}`);
    await page.mouse('mousePressed', at);
    await next();
    await page.mouse('mouseReleased', at);
    await until(() => lastCall('interrupt'), 'the stop request');
    assert.equal(lastCall('send'), undefined);
  });

  await t.test('a rejection carries the reason', async () => {
    const approval = {
      id: 'aaaaaaaa-0000-4000-8000-000000000001', tool: 'run_command', label: '运行命令',
      preview: 'npm test', question: false, can_run: true,
    };
    const streaming = host.view.edit;
    host.view.edit = (snapshot) => {
      streaming(snapshot);
      snapshot.approval = approval;
    };
    host.answers.decide = () => ({ ok: true });
    await next();
    await page.type('[data-input="rejectReason"]', '先不要运行');
    await next();
    assert.equal(await value('[data-input="rejectReason"]'), '先不要运行');
    await page.click(act('reject'));
    const sent = await until(() => lastCall('decide'), 'the decision');
    assert.deepEqual([sent.approvalId, sent.allow, sent.answer], [approval.id, false, '先不要运行']);
    host.view.edit = null;
  });

  await t.test('retry asks the server to repeat the question and leaves the draft', async () => {
    await page.type(DRAFT, '未发送的草稿');
    await page.click(act('retry-last'));
    const sent = await until(() => lastCall('retry'), 'the retry');
    const now = await state();
    assert.equal(sent.text, undefined);
    assert.deepEqual(
      [sent.expectedMode, sent.expectedScope, sent.expectedVersion],
      [now.mode, now.scope, now.version],
    );
    // No key is set, so the server refuses, and the page says so.
    await until(async () => (await text('.lqc-banner.error')).includes('密钥'), 'the reason');
    assert.equal(await value(DRAFT), '未发送的草稿');
    assert.equal(now.messages.length, messages.length);
  });

  await t.test('a branched question reaches the composer and is kept', async () => {
    await page.click('[data-key="m-0"] [data-act="msg-branch"]');
    await page.click(act('confirm-branch'));
    await until(async () => (await value(DRAFT)) === QUESTION, 'the question in the composer');
    const branch = await until(async () => {
      const now = await state();
      return now.savedDraft === QUESTION && now;
    }, 'the saved draft');
    assert.equal(branch.branchOf, id);
    // The draft of the first conversation stayed there.
    await resume();
    assert.equal(await value(DRAFT), '未发送的草稿');
  });

  await t.test('text of a new conversation waits for the next one', async () => {
    await page.click(`.lqc-rail ${act('new-chat')}`);
    await until(async () => (await value(DRAFT)) === '', 'an empty composer');
    await page.type(DRAFT, '新对话中未发送的内容');
    await resume();
    assert.equal(await value(DRAFT), '未发送的草稿');
    await page.click(`.lqc-rail ${act('new-chat')}`);
    await until(async () => (await value(DRAFT)) === '新对话中未发送的内容', 'the unsent text');
    await resume();
  });

  await t.test('a double click sends once, and the sent text is no draft any more', async () => {
    let sent = false;
    host.view.edit = (snapshot) => Object.assign(snapshot, { configured: true, busy: sent, status: `步骤 ${host.view.step}` });
    await next();
    host.answers.send = async () => {
      // Slower than the pause after which a draft is saved.
      await sleep(600);
      sent = true;
      host.view.step += 1;
      const snapshot = await state();
      host.view.edit(snapshot);
      return { ok: true, snapshot: { ...snapshot, version: `view-${host.view.step}`, revision: host.view.step } };
    };
    await page.type(DRAFT, '马上发送');
    const before = host.calls.length;
    const at = await page.locate(`.lqc-composer ${act('send')}`);
    await page.mouse('mousePressed', at);
    await page.mouse('mouseReleased', at);
    await page.shown(`.lqc-composer ${act('stop')}`);
    await page.mouse('mousePressed', at, 2);
    await page.mouse('mouseReleased', at, 2);
    await sleep(400);
    assert.deepEqual(host.calls.slice(before).map((call) => call.action).filter((name) => name !== 'state'), ['send']);
    assert.equal(await value(DRAFT), '');
    delete host.answers.send;
    host.view.edit = null;
    await page.shown(`.lqc-composer ${act('send')}`);
  });

  await t.test('a workspace that the main chat could not open is reported', async () => {
    const result = await host.tool('qwen_open', { workspace: path.join(tmp, 'mistyped') });
    await page.run((doc, params) => {
      // Sent by the host window, as the page accepts nothing else.
      doc.defaultView.parent.eval(`document.querySelector('iframe').contentWindow.postMessage(${JSON.stringify(
        { jsonrpc: '2.0', method: 'ui/notifications/tool-result', params },
      )}, '*')`);
    }, result);
    const { error } = result.structuredContent;
    assert.ok(error);
    await until(async () => (await text('body')).includes(error), 'the error was not shown');
  });

  await t.test('an empty key field does not clear the key in use', async () => {
    const { sessionId, conversationId } = await state();
    const keep = (value) => host.panel({
      action: 'key', value, save: false, expectedSessionId: sessionId, expectedConversationId: conversationId,
    });
    assert.equal((await keep(SAMPLE_KEY)).ok, true);
    await page.click('[data-tab="settings"]');
    await until(async () => (await text(act('save-key'))).includes('替换'), 'the key is not in use');
    await page.click(act('save-key'));
    await until(async () => (await text('body')).includes('请先粘贴密钥'), 'no advice was shown');
    assert.equal((await state()).configured, true);
    assert.equal((await keep('')).ok, true);
  });

  await t.test('settings text survives updates until it is saved', async () => {
    await page.click('[data-tab="settings"]');
    await page.type('#s-custom', '改动后列出验证步骤');
    await host.tool('qwen_draft', { text: '来自主聊天的草稿' });
    await page.shown('[data-key="staged"]');
    assert.equal(await value('#s-custom'), '改动后列出验证步骤');
    assert.equal(await page.run((doc) => doc.activeElement.id), 's-custom');
    assert.equal((await state()).autoRetry, true);
    await page.click('[data-bind="autoRetry"]');
    await until(async () => (await state()).autoRetry === false, 'the switch');
    assert.equal(await value('#s-custom'), '改动后列出验证步骤');
    await page.shown('[data-key="unsaved"]');
    await page.click(act('save-advanced'));
    await until(async () => (await state()).customInstructions === '改动后列出验证步骤', 'the saved text');
    await until(() => page.run((doc) => !doc.querySelector('[data-key="unsaved"]')), 'the note to go');
    assert.equal(await page.run((doc) => doc.querySelector('[data-bind="autoRetry"]').checked), false);
  });

  await t.test('the usage page sets the plan size and confirms unreported requests', async () => {
    await page.click('[data-tab="usage"]');
    await page.click(`${act('pick-plan')}[data-credits="80000"]`);
    assert.equal(await value('#u-limit'), '80000');
    await page.click(act('save-usage'));
    await until(async () => (await state()).creditLimit === 80_000, 'the plan size');
    assert.equal((await state()).usage.unreported, 2);
    await page.click(act('acknowledge-usage'));
    await until(async () => (await state()).usage.unreported === 0, 'the confirmation');
    await until(() => page.run((doc) => !doc.querySelector('[data-key="unreported"]')), 'the notice to go');
    await page.click('[data-tab="settings"]');
  });

  await t.test('the composer shows the model in use whatever the filter says', async () => {
    await page.type('[data-input="modelFilter"]', 'qwen4');
    await page.click('[data-tab="chat"]');
    await page.shown('[data-bind="model"]');
    const inUse = (await host.tool('qwen_status')).structuredContent.model;
    assert.equal(inUse, 'glm-5.4');
    assert.equal(await value('[data-bind="model"]'), inUse);
    const offered = await page.run((doc) => Array.from(doc.querySelectorAll('[data-bind="model"] option'), (o) => o.value));
    assert.ok(offered.includes('qwen4-max') && !offered.includes('qwen3.8-max'), offered.join());
  });

  await t.test('a failed copy shows the text instead of claiming success', async () => {
    // Replaced before the click, so the test never touches the real clipboard.
    await page.run((doc) => {
      doc.defaultView.navigator.clipboard.writeText = () => Promise.reject(new Error('blocked'));
      doc.execCommand = () => false;
    });
    await page.click(`.lqc-rail [data-key="${id}"] ${act('export-md')}`);
    await page.shown('.lqc-copy-box');
    const box = await page.run((doc) => {
      const el = doc.querySelector('.lqc-copy-box');
      return { text: el.value, selected: el.selectionEnd - el.selectionStart, active: doc.activeElement === el };
    });
    assert.match(box.text, /^# 保存的会话/);
    assert.equal(box.selected, box.text.length);
    assert.equal(box.active, true);
    assert.ok(!(await text('.lqc-main')).includes('已复制'));
    await page.press('Escape');
    await until(() => page.run((doc) => !doc.querySelector('.lqc-modal')), 'the dialog to close');
  });

  await t.test('says when the server does not answer, until it does again', async () => {
    host.answers.state = () => { throw new Error('the server has ended'); };
    await page.shown('.lqc-banner.error');
    assert.match(await text('.lqc-banner.error'), /连接/);
    delete host.answers.state;
    await until(() => page.run((doc) => !doc.querySelector('.lqc-banner.error')), 'the notice to go');
  });

  await t.test('Git errors are shown', async () => {
    host.answers.git_status = () => ({ ok: true, git: null, diff: '', diffError: 'Git 返回错误：示例' });
    await page.click('[data-tab="git"]');
    await page.shown('[data-key="git-error"]');
    assert.match(await text('[data-key="git-error"]'), /示例/);
    assert.ok(!(await text('.lqc-body')).includes('未检测到'), 'an unreadable repository is not called missing');
    await page.click('[data-tab="chat"]');
  });

  await t.test('waits for the system folder window without blocking', async () => {
    const replies = [{ ok: true, pending: true }, { ok: true, pending: true }, { ok: true, cancelled: true }];
    host.answers.pick_folder = () => replies.shift();
    await page.click(`.lqc-ws-bar ${act('pick-folder')}`);
    await page.shown('[data-key="picking"]');
    await until(() => page.run((doc) => !doc.querySelector('[data-key="picking"]')), 'the end of the wait');
    assert.deepEqual(
      host.calls.filter((call) => call.action === 'pick_folder').map((call) => call.start === true),
      [true, false, false],
    );
  });

  await t.test('a folder path can be typed', async () => {
    await page.click(`.lqc-ws-bar ${act('browse-dirs')}`);
    const missing = path.join(tmp, 'missing');
    await page.type('#dir-path', missing);
    await page.press('Enter');
    await until(async () => (await text('.lqc-modal')).includes('找不到'), 'the error');
    assert.equal(await value('#dir-path'), missing);
    if (process.platform === 'win32') {
      const root = path.parse(tmp).root;
      await page.type('#dir-path', root);
      await page.click(act('go-dir'));
      await page.click(`${act('browse-dirs')}[data-path="::drives"]`);
      await page.shown(`.lqc-modal [data-path=${JSON.stringify(root)}]`);
      assert.equal(await page.run((doc) => Boolean(doc.querySelector('.lqc-modal [data-act="choose-dir"]'))), false);
    }
    await page.type('#dir-path', dir.second);
    await page.press('Enter');
    await until(async () => (await text('.lqc-modal')).includes('inner'), 'the folder list');
    await page.click(`.lqc-modal ${act('choose-dir')}`);
    await until(async () => (await state()).project === dir.second, 'the new project');
  });

  await t.test('connects again after the host refused the first time', async () => {
    await page.run((doc) => {
      window.refuseOnce = true;
      doc.defaultView.location.reload();
    });
    await until(async () => /连接宿主失败/.test(await page.run((doc) => doc.body?.innerText ?? '')), 'the refusal');
    await page.click(act('reconnect'));
    await page.shown('.lqc-body');
    assert.equal(await page.run((doc) => doc.body.innerText.includes('连接宿主失败')), false);
  });

  await t.test('runs without errors in the page', async () => {
    await sleep(300);
    assert.deepEqual(page.problems, []);
  });
});
