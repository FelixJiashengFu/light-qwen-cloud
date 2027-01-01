import { readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { build } from 'esbuild';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '..');
const HTML_PATH = path.join(ROOT, 'dist', 'app.html');

const info = await stat(HTML_PATH);
if (info.size === 0 || info.size > 2 * 1024 * 1024) {
  throw new Error(`Unexpected dist/app.html size: ${info.size} bytes`);
}
const html = await readFile(HTML_PATH, 'utf8');

// Load the renderer alone. The time limit also ends an endless loop.
const bundle = await build({
  entryPoints: [path.join(ROOT, 'src', 'markdown.ts')],
  bundle: true,
  write: false,
  format: 'iife',
  globalName: 'md',
  target: 'chrome120',
});
const sandbox = vm.createContext({});
vm.runInContext(bundle.outputFiles[0].text, sandbox);
const TIME_LIMIT_MS = 1000;
function run(name, ...args) {
  sandbox.args = args;
  try {
    return vm.runInContext(`md.${name}(...args)`, sandbox, { timeout: TIME_LIMIT_MS });
  } catch (e) {
    return `failed: ${e.message}`;
  }
}
const markdown = (text) => run('renderMarkdown', text, true, []);
const classes = (html) => [...html.matchAll(/class="lqc-diff-(\w+)"/g)].map((m) => m[1]).join(' ');

const spaces = ' '.repeat(50_000);
// Each of these once took seconds or never returned.
const hostile = {
  'line separator in a heading': '# Title\u2028rest',
  'paragraph separator in a heading': '# Title\u2029rest',
  'lone carriage return': '# Title\rrest',
  'heading without text': '#  \n##\n# ',
  'table-like line with many spaces': `a | b\n${spaces}x`,
  'table-like line with many dashes': `a | b\n${'- '.repeat(50_000)}x`,
  'many opening brackets': '['.repeat(60_000),
  'many asterisks': '*a'.repeat(30_000),
  'many backticks': '`'.repeat(60_000),
  'many spaces before text': `${spaces}- x\n${spaces}1. y\n${spaces}`,
};
const gitDiff = [
  ' a.sql | 2 +-',
  'diff --git a/a.sql b/a.sql',
  '--- a/a.sql',
  '+++ b/a.sql',
  '@@ -1,3 +1,3 @@ select',
  '-const a = 1;',
  '+const a = 2;',
  ' same',
  '--- removed note',
  '+++ added',
  'diff --git a/b b/b',
  '--- a/b',
  '+++ b/b',
  '@@@ -1,2 -1,2 +1,2 @@@',
  '- ours',
  ' -theirs',
  '++merged',
  '  same',
].join('\n');

const checks = [
  ['token slot on the html element, once', /<html [^>]*data-panel-token="__LQC_PANEL_TOKEN__"/.test(html) && html.split('__LQC_PANEL_TOKEN__').length === 2],
  ...Object.entries(hostile).map(([name, text]) => [`quick with ${name}`, !markdown(text).startsWith('failed')]),
  ['separators count as line breaks', markdown('# Title\u2028rest') === markdown('# Title\nrest')],
  ['Windows line endings', markdown('# a\r\n\r\nb\r\n') === markdown('# a\n\nb\n')],
  ['tables', /<th>a<\/th>.*<td>2<\/td>/s.test(markdown('| a | b |\n|:--|--:|\n| 1 | 2 |'))],
  ['no table without dashes', !markdown('a | b\n| |').includes('<table')],
  ['lists and headings end a paragraph', /<p[^>]*>a<\/p><ul.*<\/ul><p[^>]*>c<\/p><h2/s.test(markdown('a\n- b\nc\n# d'))],
  ['links', markdown('[a](https://example.com/b)').includes('href="https://example.com/b"')],
  ['markup is escaped', !/<(img|script)/.test(markdown('<img src=x onerror=alert(1)>\n# <script>\n> <img>'))],
  ['code block ids are unique per message', run('renderMarkdown', '```\nx\n```', false, [], 'm-3-').includes('data-copy-code="m-3-0"')],
  ['git diff colours', classes(run('renderGitDiff', gitDiff)) === 'ctx ctx ctx ctx ctx del add ctx del add ctx ctx ctx ctx del del add ctx'],
  ['preview colours', classes(run('renderDiffLines', '- a\n+ b\n-c\n  d')) === 'del add ctx ctx'],
  ['contains ui/initialize handshake', html.includes('ui/initialize')],
  ['calls qwen_panel_rpc', html.includes('qwen_panel_rpc')],
  ['no external script src', !/<script[^>]+src=["']https?:/i.test(html)],
  ['no external stylesheet link', !/<link[^>]+href=["']https?:/i.test(html)],
  ['no localStorage usage', !/\blocalStorage\b/.test(html)],
  ['no sessionStorage usage', !/\bsessionStorage\b/.test(html)],
  ['no indexedDB usage', !/\bindexedDB\b/.test(html)],
];

let failed = false;
for (const [label, ok] of checks) {
  if (!ok) {
    console.error(`FAIL: ${label}`);
    failed = true;
  } else {
    console.log(`OK: ${label}`);
  }
}
if (failed) process.exit(1);
console.log(`Verified ${HTML_PATH} (${(info.size / 1024).toFixed(1)} KiB)`);
