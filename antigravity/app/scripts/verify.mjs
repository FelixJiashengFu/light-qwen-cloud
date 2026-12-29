import { readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '..');
const HTML_PATH = path.join(ROOT, 'dist', 'app.html');

const info = await stat(HTML_PATH);
if (info.size === 0 || info.size > 2 * 1024 * 1024) {
  throw new Error(`Unexpected dist/app.html size: ${info.size} bytes`);
}
const html = await readFile(HTML_PATH, 'utf8');

const checks = [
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
