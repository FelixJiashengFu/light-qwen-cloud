// Strict HTML-escaping Markdown renderer. Never injects raw HTML or executes markup.
export function esc(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

const KEYWORDS = new Set([
  'as', 'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue',
  'def', 'defer', 'do', 'elif', 'else', 'enum', 'except', 'export', 'extern',
  'false', 'False', 'final', 'finally', 'fn', 'for', 'from', 'func', 'function',
  'if', 'impl', 'import', 'in', 'interface', 'is', 'let', 'loop', 'match', 'mod',
  'mut', 'new', 'None', 'not', 'null', 'or', 'and', 'pass', 'pub', 'raise', 'ref',
  'return', 'self', 'static', 'struct', 'switch', 'this', 'throw', 'trait', 'true',
  'True', 'try', 'type', 'use', 'var', 'while', 'with', 'yield', 'local', 'end',
  'SELECT', 'FROM', 'WHERE', 'INSERT', 'UPDATE', 'DELETE', 'JOIN', 'CREATE', 'TABLE',
]);

export function highlightCode(lang: string, raw: string): string {
  const lower = lang.trim().toLowerCase();
  if (lower === 'diff' || lower === 'patch') {
    return raw
      .split('\n')
      .map((line) => {
        if (line.startsWith('+++') || line.startsWith('---') || line.startsWith('@@')) {
          return `<span class="tok-meta">${esc(line)}</span>`;
        }
        if (line.startsWith('+')) return `<span class="tok-add">${esc(line)}</span>`;
        if (line.startsWith('-')) return `<span class="tok-del">${esc(line)}</span>`;
        return esc(line);
      })
      .join('\n');
  }
  const hasHash = ['py', 'python', 'sh', 'zsh', 'bash', 'shell', 'toml', 'yaml', 'yml', 'dockerfile', 'makefile', 'r', 'ruby', 'nix'].includes(lower);
  const hasSlash = ['rs', 'rust', 'js', 'jsx', 'javascript', 'ts', 'tsx', 'typescript', 'java', 'c', 'cpp', 'go', 'swift', 'kotlin', 'css', 'scss', 'zig', 'typst'].includes(lower);
  const hasDash = ['sql', 'lua'].includes(lower);

  const out: string[] = [];
  let i = 0;
  while (i < raw.length) {
    const ch = raw[i];
    if ((hasHash && ch === '#') || (hasSlash && raw.startsWith('//', i)) || (hasDash && raw.startsWith('--', i))) {
      const end = raw.indexOf('\n', i);
      const stop = end === -1 ? raw.length : end;
      out.push(`<span class="tok-com">${esc(raw.slice(i, stop))}</span>`);
      i = stop;
    } else if (hasSlash && raw.startsWith('/*', i)) {
      const end = raw.indexOf('*/', i + 2);
      const stop = end === -1 ? raw.length : end + 2;
      out.push(`<span class="tok-com">${esc(raw.slice(i, stop))}</span>`);
      i = stop;
    } else if (ch === '"' || ch === "'" || ch === '`') {
      let j = i + 1;
      while (j < raw.length) {
        if (raw[j] === '\\') { j += 2; continue; }
        if (raw[j] === ch) { j += 1; break; }
        j += 1;
      }
      out.push(`<span class="tok-str">${esc(raw.slice(i, j))}</span>`);
      i = j;
    } else if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z_]/.test(raw[i - 1]))) {
      let j = i + 1;
      while (j < raw.length && /[0-9A-Za-z_.]/.test(raw[j])) j += 1;
      out.push(`<span class="tok-num">${esc(raw.slice(i, j))}</span>`);
      i = j;
    } else if (/[A-Za-z_]/.test(ch)) {
      let j = i + 1;
      while (j < raw.length && /[A-Za-z0-9_]/.test(raw[j])) j += 1;
      const word = raw.slice(i, j);
      if (KEYWORDS.has(word)) {
        out.push(`<span class="tok-kw">${esc(word)}</span>`);
      } else if (raw[j] === '(' || raw[j] === '!') {
        out.push(`<span class="tok-fn">${esc(word)}</span>`);
      } else if (/^[A-Z]/.test(word)) {
        out.push(`<span class="tok-ty">${esc(word)}</span>`);
      } else {
        out.push(esc(word));
      }
      i = j;
    } else {
      out.push(esc(ch));
      i += 1;
    }
  }
  return out.join('');
}

const FILE_RE = /^([A-Za-z0-9_.\-/]+\.[A-Za-z0-9]{1,10})(?::(\d+))?$/;

function renderInline(text: string, hasProject: boolean): string {
  // Put inline code aside first. Its inner markdown is never interpreted, and
  // marks around it, as in **`name`**, still belong together.
  const spans: string[] = [];
  const aside = (_m: string, inner: string): string => {
    const match = hasProject && !inner.startsWith('http') && !inner.includes('..') && FILE_RE.exec(inner);
    spans.push(
      match
        ? `<button type="button" class="lqc-file-chip" data-open-file="${esc(match[1])}" title="在 Antigravity 中打开 ${esc(match[1])}">${esc(inner)}</button>`
        : `<code class="lqc-inline-code">${esc(inner)}</code>`,
    );
    return `\0${spans.length - 1}\0`;
  };
  return esc(text.replace(/\0/g, '').replace(/`([^`\n]+)`/g, aside))
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/~~([^~]+)~~/g, '<del>$1</del>')
    // Spaces inside the marks mean a multiplication, as in 2 * 3 * 4.
    .replace(/(^|[^*])\*(?![\s*])([^*\n]*[^*\s])\*(?!\*)/g, '$1<em>$2</em>')
    .replace(/\[([^[\]]+)\]\((https?:\/\/[^\s)\0]+)\)/g, (_m, label, url) => {
      return `<a href="${url}" class="lqc-md-link" data-ext-link="${url}">${label}</a>`;
    })
    .replace(/\0(\d+)\0/g, (_m, n) => spans[Number(n)]);
}

// Starts a block of its own, so a running paragraph ends before it.
const BLOCK_START = /^(?:\s*(?:`{3,}|~{3,})|>|#{1,4}\s|\s*(?:[-*+]|\d+\.)\s)/;

// Written without nested repetition: long runs of spaces must stay cheap.
function isTableRule(line: string | undefined): boolean {
  return line !== undefined && line.includes('-') && /^[-:| ]+$/.test(line.trim());
}

/** `prefix` makes the code block ids unique across messages. */
export function renderMarkdown(source: string, hasProject: boolean, codeBlocks: string[], prefix = ''): string {
  // `.` does not match U+2028 and U+2029, so they have to count as line breaks.
  const lines = source.replace(/\r\n?|[\u2028\u2029]/g, '\n').split('\n');
  const out: string[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block, which is indented within a list
    const fence = /^(\s*)(`{3,}(?=[^`]*$)|~{3,})\s*([^\s`~]*)/.exec(line);
    if (fence) {
      const marker = fence[2];
      const lang = fence[3] || 'text';
      const indent = new RegExp(`^\\s{0,${fence[1].length}}`);
      // Deeper marks belong to the code, as in a docstring. A tab is four columns.
      const depth = (s: string) => s.slice(0, s.length - s.trimStart().length).replace(/\t/g, '    ').length;
      const limit = depth(line) + 3;
      const end = new RegExp(`^${marker}${marker[0]}*\\s*$`);
      const bodyLines: string[] = [];
      i += 1;
      while (i < lines.length && !(end.test(lines[i].trimStart()) && depth(lines[i]) <= limit)) {
        bodyLines.push(lines[i].replace(indent, ''));
        i += 1;
      }
      if (i < lines.length) i += 1;
      const rawCode = bodyLines.join('\n');
      const idx = codeBlocks.length;
      codeBlocks.push(rawCode);
      out.push(
        `<div class="lqc-code-card">
          <div class="lqc-code-head">
            <span class="lqc-code-lang">${esc(lang)} · ${bodyLines.length} 行</span>
            <div class="lqc-code-actions">
              <button type="button" class="lqc-mini-btn" data-attach-code="${prefix}${idx}" title="附加到 Antigravity">附加</button>
              <button type="button" class="lqc-mini-btn" data-copy-code="${prefix}${idx}">复制</button>
            </div>
          </div>
          <pre><code>${highlightCode(lang, rawCode)}</code></pre>
        </div>`,
      );
      continue;
    }

    // Horizontal rule
    if (/^\s*([-*_]){3,}\s*$/.test(line)) {
      out.push('<hr class="lqc-hr">');
      i += 1;
      continue;
    }

    // Heading
    const heading = /^(#{1,4})\s+(.*)$/.exec(line);
    if (heading) {
      const lvl = heading[1].length;
      out.push(`<h${lvl + 1} class="lqc-h">${renderInline(heading[2], hasProject)}</h${lvl + 1}>`);
      i += 1;
      continue;
    }

    // Markdown table
    if (line.includes('|') && isTableRule(lines[i + 1])) {
      const parseRow = (r: string) =>
        r.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());
      const head = parseRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].includes('|') && lines[i].trim() !== '') {
        rows.push(parseRow(lines[i]));
        i += 1;
      }
      const thead = `<thead><tr>${head.map((c) => `<th>${renderInline(c, hasProject)}</th>`).join('')}</tr></thead>`;
      const tbody = `<tbody>${rows
        .map((r) => `<tr>${head.map((_h, col) => `<td>${renderInline(r[col] ?? '', hasProject)}</td>`).join('')}</tr>`)
        .join('')}</tbody>`;
      out.push(`<div class="lqc-table-wrap"><table class="lqc-table">${thead}${tbody}</table></div>`);
      continue;
    }

    // Blockquote
    if (line.startsWith('>')) {
      const bq: string[] = [];
      while (i < lines.length && lines[i].startsWith('>')) {
        bq.push(lines[i].replace(/^>\s?/, ''));
        i += 1;
      }
      out.push(`<blockquote class="lqc-bq">${bq.map((l) => renderInline(l, hasProject)).join('<br>')}</blockquote>`);
      continue;
    }

    // List (including task list)
    if (/^\s*([-*+]|\d+\.)\s+/.test(line)) {
      const ordered = /^\s*\d+\./.test(line);
      const items: string[] = [];
      while (i < lines.length && /^\s*([-*+]|\d+\.)\s+/.test(lines[i])) {
        const text = lines[i].replace(/^\s*([-*+]|\d+\.)\s+/, '');
        // Steps keep their own numbers, since text or code may stand between
        // them, and one list can hold points below a step.
        const number = /^\s*(\d+)\./.exec(lines[i]);
        const deep = /^\s{2}/.test(lines[i]) ? ' lqc-deep' : '';
        const task = /^\[([ xX])\]\s+(.*)$/.exec(text);
        if (task) {
          const checked = task[1].toLowerCase() === 'x';
          items.push(`<li class="lqc-task${deep}"><span class="lqc-check">${checked ? '☑' : '☐'}</span>${renderInline(task[2], hasProject)}</li>`);
        } else {
          const mark = number ? `value="${Number(number[1])}" class="lqc-step${deep}"` : `class="lqc-point${deep}"`;
          items.push(`<li ${mark}>${renderInline(text, hasProject)}</li>`);
        }
        i += 1;
      }
      out.push(ordered ? `<ol class="lqc-list">${items.join('')}</ol>` : `<ul class="lqc-list">${items.join('')}</ul>`);
      continue;
    }

    // Blank line
    if (line.trim() === '') {
      i += 1;
      continue;
    }

    // Paragraph. Nothing above claimed this line, so it is always taken;
    // otherwise an unusual line would never be passed.
    const para: string[] = [line];
    i += 1;
    while (i < lines.length && lines[i].trim() !== '' && !BLOCK_START.test(lines[i])) {
      para.push(lines[i]);
      i += 1;
    }
    out.push(`<p class="lqc-p">${para.map((l) => renderInline(l, hasProject)).join('<br>')}</p>`);
  }
  return out.join('');
}

function diffLine(kind: 'add' | 'del' | 'ctx', line: string): string {
  return `<div class="lqc-diff-${kind}">${esc(line)}</div>`;
}

/** Previews made by this app: a sign and a space before each changed line. */
export function renderDiffLines(preview: string): string {
  return preview
    .split('\n')
    .map((line) => diffLine(line.startsWith('+ ') ? 'add' : line.startsWith('- ') ? 'del' : 'ctx', line))
    .join('');
}

/**
 * Git output: no space after the sign. Signs count only after an `@@` line,
 * because file headers and removed lines such as `-- note` both begin with `---`.
 */
export function renderGitDiff(diff: string): string {
  // Number of sign columns. A merge has one for each parent.
  let signs = 0;
  return diff
    .split('\n')
    .map((line) => {
      const hunk = /^(@@+) /.exec(line);
      if (hunk) {
        signs = hunk[1].length - 1;
        return diffLine('ctx', line);
      }
      if (line.startsWith('diff --')) signs = 0;
      const sign = line.slice(0, signs);
      return diffLine(sign.includes('+') ? 'add' : sign.includes('-') ? 'del' : 'ctx', line);
    })
    .join('');
}
