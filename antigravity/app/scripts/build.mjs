import { build } from 'esbuild';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '..');
const REPO = path.resolve(ROOT, '..', '..');
const DIST = path.join(ROOT, 'dist');

await mkdir(DIST, { recursive: true });

const cssText = await readFile(path.join(ROOT, 'src', 'styles.css'), 'utf8');
const { version } = JSON.parse(await readFile(path.join(ROOT, 'package.json'), 'utf8'));
const logoSvg = (await readFile(path.join(REPO, 'harness', 'package', 'icon.svg'), 'utf8')).trim();

const bundle = await build({
  entryPoints: [path.join(ROOT, 'src', 'main.ts')],
  bundle: true,
  write: false,
  format: 'iife',
  platform: 'browser',
  target: 'chrome120',
  minify: true,
  define: {
    __LQC_VERSION__: JSON.stringify(version),
    __LQC_LOGO__: JSON.stringify(logoSvg),
  },
  legalComments: 'eof',
});

const safeJs = bundle.outputFiles[0].text.replace(/<\/script/gi, '<\\/script');
const safeCss = cssText.replace(/<\/style/gi, '<\\/style');

const html = `<!doctype html>
<html lang="zh-CN" data-panel-token="__LQC_PANEL_TOKEN__">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Light QwenCloud</title>
<style>${safeCss}</style>
</head>
<body>
<div id="app" class="lqc-root"></div>
<script>${safeJs}</script>
</body>
</html>
`;

const outFile = path.join(DIST, 'app.html');
await writeFile(outFile, html, 'utf8');
const kib = (Buffer.byteLength(html, 'utf8') / 1024).toFixed(1);
console.log(`Built antigravity/app/dist/app.html (${kib} KiB)`);
