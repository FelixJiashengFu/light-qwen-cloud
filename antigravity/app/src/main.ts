import { HostBridge, type GitInfo, type Snapshot, type ToolPayload } from './bridge';
import { esc, renderDiffLines, renderMarkdown } from './markdown';

declare const __LQC_LOGO__: string;

type Tab = 'chat' | 'files' | 'git' | 'history' | 'usage' | 'settings';
type ModalKind =
  | null
  | { kind: 'yolo' }
  | { kind: 'undo' }
  | { kind: 'branch'; index: number; role: string; preview: string }
  | { kind: 'dir'; current: string; parent: string | null; entries: { name: string; path: string }[] }
  | { kind: 'rename'; id: string; title: string }
  | { kind: 'delete'; id: string; title: string }
  | { kind: 'import'; items: { index: number; id: string; title: string; source: string; updated: number; count: number; preview: string }[] }
  | { kind: 'find' }
  | { kind: 'templates' };

const KEY_PAGE = 'https://home.qwencloud.com/api-keys?region=ap-southeast-1';
const PLAN_PAGE = 'https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1';
const PLAN_DOC = 'https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview';

function fmtNum(n: number): string {
  return n.toLocaleString('en-US');
}
function fmtTime(ts: number): string {
  if (!ts) return '';
  const d = new Date(ts);
  return `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}
function baseName(p: string): string {
  if (!p) return '未选择项目';
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || p;
}
function modeLabel(mode: Snapshot['mode']): string {
  return {
    Chat: '仅对话',
    Read: '只读分析',
    AutoRead: '读自动 · 写确认',
    Review: '逐项确认',
    Yolo: 'YOLO',
  }[mode];
}
function scopeLabel(scope: Snapshot['scope']): string {
  return {
    All: '全部',
    Recent12: '近 12 轮',
    Recent8: '近 8 轮',
    Recent4: '近 4 轮',
    Current: '仅本条',
  }[scope];
}

class QwenApp {
  private root: HTMLElement;
  private bridge: HostBridge;
  private snap: Snapshot | null = null;
  private tab: Tab = 'chat';
  private draftText = '';
  private keyInput = '';
  private saveKey = false;
  private modelFilter = '';
  private historyFilter = '';
  private findQuery = '';
  private fileQuery = '';
  private fileList: string[] = [];
  private filePreview: { path: string; totalLines: number; first: number; last: number; content: string } | null = null;
  private gitData: { git: GitInfo | null; diff: string; selectedFile: string; staged: boolean } = {
    git: null,
    diff: '',
    selectedFile: '',
    staged: false,
  };
  private approvalAnswer = '';
  private errorMsg = '';
  private toastMsg = '';
  private modal: ModalKind = null;
  private codeBlocks: string[] = [];
  private lastConversationId = '';
  private pollTimer: number | null = null;
  private polling = false;
  private saveDraftTimer: number | null = null;
  private dirtyDraft = false;
  private toastTimer: number | null = null;
  private composing = false;
  private pendingRender = false;

  constructor(root: HTMLElement) {
    this.root = root;
    this.bridge = new HostBridge({
      onToolPayload: (payload) => this.handleToolPayload(payload),
      onThemeChanged: () => this.render(),
    });
    this.bindEvents();
    this.render();
    void this.start();
  }

  private async start() {
    try {
      await this.bridge.connect();
    } catch (e) {
      this.errorMsg = `连接宿主失败：${e instanceof Error ? e.message : String(e)}`;
      this.render();
      return;
    }
    await this.pollOnce(false);
    this.schedulePoll();
  }

  private handleToolPayload(payload: ToolPayload) {
    if (payload.tab && ['chat', 'files', 'git', 'history', 'usage', 'settings'].includes(payload.tab)) {
      this.tab = payload.tab as Tab;
    }
    void this.pollOnce(false).then(() => {
      if (this.tab === 'files' && this.snap?.project) void this.loadFiles();
      if (this.tab === 'git' && this.snap?.project) void this.loadGit();
    });
  }

  private schedulePoll() {
    if (this.pollTimer !== null) window.clearTimeout(this.pollTimer);
    const delay = this.snap?.busy ? 280 : 1100;
    this.pollTimer = window.setTimeout(async () => {
      await this.pollOnce(true);
      this.schedulePoll();
    }, delay);
  }

  private async pollOnce(conditional: boolean) {
    if (this.polling) return;
    this.polling = true;
    try {
      const payload: Record<string, unknown> = { action: 'state' };
      if (conditional && this.snap?.version) {
        payload.ifVersion = this.snap.version;
      }
      const reply = await this.bridge.poll(payload);
      if (reply.ok && reply.unchanged) return;
      if (reply.ok && reply.snapshot) {
        this.applySnapshot(reply.snapshot);
      } else if (!reply.ok && reply.error) {
        this.errorMsg = reply.error;
        this.render();
      }
    } catch {
      // ignore transient poll abort on panel close
    } finally {
      this.polling = false;
    }
  }

  private applySnapshot(next: Snapshot) {
    const convChanged = next.conversationId !== this.lastConversationId;
    const prevMsgs = this.snap?.messages.length ?? 0;
    this.snap = next;
    if (convChanged) {
      this.lastConversationId = next.conversationId;
      this.draftText = next.savedDraft ?? '';
      this.dirtyDraft = false;
      this.approvalAnswer = '';
    }
    this.errorMsg = next.warning ?? '';
    this.render();
    if (this.tab === 'chat' && next.messages.length !== prevMsgs) {
      const body = this.root.querySelector<HTMLElement>('.lqc-body');
      if (body && next.busy) body.scrollTop = body.scrollHeight;
    }
  }

  private bound(payload: Record<string, unknown>): Record<string, unknown> {
    if (!this.snap) return payload;
    const action = String(payload.action || '');
    const out: Record<string, unknown> = { ...payload };
    if (!['state', 'workspace', 'pick_folder', 'reconnect', 'browse_dirs'].includes(action)) {
      out.expectedSessionId = this.snap.sessionId;
      out.expectedConversationId = this.snap.conversationId;
    }
    if (action === 'send') {
      out.expectedMode = this.snap.mode;
      out.expectedScope = this.snap.scope;
      out.expectedVersion = this.snap.version;
    }
    return out;
  }

  private async act(payload: Record<string, unknown>, onOk?: (reply: Record<string, unknown>) => void) {
    this.errorMsg = '';
    const reply = await this.bridge.mutate(this.bound(payload));
    if (!reply.ok) {
      this.errorMsg = reply.error || '操作失败。';
      this.render();
      return;
    }
    if (reply.editorText !== undefined && typeof reply.editorText === 'string') {
      this.draftText = reply.editorText;
      this.scheduleSaveDraft();
    }
    if (reply.snapshot) {
      this.applySnapshot(reply.snapshot);
    }
    onOk?.(reply);
    this.render();
  }

  private toast(msg: string) {
    this.toastMsg = msg;
    if (this.toastTimer !== null) window.clearTimeout(this.toastTimer);
    this.toastTimer = window.setTimeout(() => {
      this.toastMsg = '';
      this.render();
    }, 2800);
    this.render();
  }

  private scheduleSaveDraft() {
    this.dirtyDraft = true;
    if (this.saveDraftTimer !== null) window.clearTimeout(this.saveDraftTimer);
    this.saveDraftTimer = window.setTimeout(() => {
      if (!this.snap || !this.dirtyDraft) return;
      this.dirtyDraft = false;
      void this.bridge.mutate(this.bound({ action: 'save_draft', text: this.draftText }));
    }, 350);
  }

  private async loadFiles() {
    if (!this.snap?.project) return;
    const reply = await this.bridge.mutate(this.bound({ action: 'browse_files', query: this.fileQuery, limit: 200 }));
    if (reply.ok && Array.isArray(reply.files)) {
      this.fileList = reply.files as string[];
      this.render();
    } else if (!reply.ok && reply.error) {
      this.errorMsg = reply.error;
      this.render();
    }
  }

  private async openFilePreview(rel: string, first = 1, last = 120) {
    const reply = await this.bridge.mutate(this.bound({ action: 'file_preview', path: rel, first, last }));
    if (reply.ok) {
      this.filePreview = {
        path: String(reply.path || rel),
        totalLines: Number(reply.totalLines || 1),
        first: Number(reply.first || 1),
        last: Number(reply.last || 1),
        content: String(reply.content || ''),
      };
      this.render();
    } else {
      this.errorMsg = reply.error || '无法读取文件。';
      this.render();
    }
  }

  private async loadGit(path = '', staged = false) {
    if (!this.snap?.project) return;
    const reply = await this.bridge.mutate(this.bound({ action: 'git_status', path, staged }));
    if (reply.ok) {
      this.gitData = {
        git: (reply.git as GitInfo | null) ?? null,
        diff: String(reply.diff || ''),
        selectedFile: path,
        staged,
      };
      this.render();
    }
  }

  private async openDirBrowser(startPath = '') {
    const reply = await this.bridge.mutate({ action: 'browse_dirs', path: startPath });
    if (reply.ok) {
      this.modal = {
        kind: 'dir',
        current: String(reply.current || ''),
        parent: (reply.parent as string | null) ?? null,
        entries: (reply.entries as { name: string; path: string }[]) || [],
      };
      this.render();
    } else {
      this.errorMsg = reply.error || '无法浏览目录。';
      this.render();
    }
  }

  private async pickFolderNative() {
    const reply = await this.bridge.mutate({ action: 'pick_folder' });
    if (reply.ok && typeof reply.path === 'string' && reply.path) {
      await this.act({ action: 'workspace', path: reply.path, sessionId: 'antigravity' });
      if (this.tab === 'files') void this.loadFiles();
      if (this.tab === 'git') void this.loadGit();
    } else if (!reply.ok) {
      void this.openDirBrowser(this.snap?.project || '');
    }
  }

  private copyText(text: string) {
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(text).then(() => this.toast('已复制到剪贴板'));
    } else {
      this.toast('当前环境不支持直接复制');
    }
  }

  private bindEvents() {
    this.root.addEventListener('compositionstart', () => {
      this.composing = true;
    });
    this.root.addEventListener('compositionend', () => {
      this.composing = false;
      if (this.pendingRender) {
        this.pendingRender = false;
        this.render();
      }
    });

    this.root.addEventListener('click', (e) => {
      const target = (e.target as HTMLElement | null)?.closest<HTMLElement>(
        '[data-act],[data-tab],[data-open-file],[data-copy-code],[data-attach-code],[data-ext-link]',
      );
      if (!target) return;

      if (target.dataset.extLink) {
        e.preventDefault();
        void this.bridge.openLink(target.dataset.extLink);
        return;
      }
      if (target.dataset.openFile) {
        const rel = target.dataset.openFile;
        if (this.snap?.project) {
          const abs = `${this.snap.project.replace(/[\\/]+$/, '')}/${rel}`;
          void this.bridge.openFileInAntigravity(abs).then((ok) => {
            if (!ok) {
              this.tab = 'files';
              void this.openFilePreview(rel);
            }
          });
        }
        return;
      }
      if (target.dataset.copyCode !== undefined) {
        const code = this.codeBlocks[Number(target.dataset.copyCode)] ?? '';
        this.copyText(code);
        return;
      }
      if (target.dataset.attachCode !== undefined) {
        const code = this.codeBlocks[Number(target.dataset.attachCode)] ?? '';
        void this.bridge.attachContext('Qwen 代码片段', '来自 Light QwenCloud 的代码片段', code).then((ok) => {
          this.toast(ok ? '已附加到 Antigravity 上下文' : '当前视图不支持附加上下文');
        });
        return;
      }
      if (target.dataset.tab) {
        const next = target.dataset.tab as Tab;
        this.tab = next;
        this.render();
        if (next === 'files' && this.snap?.project) void this.loadFiles();
        if (next === 'git' && this.snap?.project) void this.loadGit();
        return;
      }
      const act = target.dataset.act;
      if (act === 'close-modal' && target.classList.contains('lqc-modal-backdrop') && e.target !== target) {
        return;
      }
      if (act) void this.handleAction(act, target);
    });

    this.root.addEventListener('change', (e) => {
      const el = e.target as HTMLSelectElement | HTMLInputElement | null;
      if (!el?.dataset.bind) return;
      const key = el.dataset.bind;
      if (key === 'model') {
        void this.act({ action: 'configure', model: el.value });
      } else if (key === 'thinking') {
        void this.act({ action: 'configure', thinking: el.value });
      } else if (key === 'scope') {
        void this.act({ action: 'scope', scope: el.value });
      } else if (key === 'mode') {
        const next = el.value as Snapshot['mode'];
        if (next === 'Yolo') {
          this.modal = { kind: 'yolo' };
          this.render();
        } else {
          void this.act({ action: 'configure', mode: next });
        }
      } else if (key === 'saveKey') {
        this.saveKey = (el as HTMLInputElement).checked;
      } else if (key === 'share') {
        void this.act({ action: 'configure', share: (el as HTMLInputElement).checked });
      } else if (key === 'loadInst') {
        void this.act({ action: 'configure', loadProjectInstructions: (el as HTMLInputElement).checked });
      } else if (key === 'gitStaged') {
        void this.loadGit(this.gitData.selectedFile, (el as HTMLInputElement).checked);
      }
    });

    this.root.addEventListener('input', (e) => {
      const el = e.target as HTMLInputElement | HTMLTextAreaElement | null;
      if (!el?.dataset.input) return;
      const k = el.dataset.input;
      if (k === 'draft') {
        this.draftText = el.value;
        this.scheduleSaveDraft();
      } else if (k === 'key') {
        this.keyInput = el.value;
      } else if (k === 'approvalAnswer') {
        this.approvalAnswer = el.value;
      } else if (k === 'historyFilter') {
        this.historyFilter = el.value;
        this.render();
      } else if (k === 'modelFilter') {
        this.modelFilter = el.value;
        this.render();
      } else if (k === 'fileQuery') {
        this.fileQuery = el.value;
      } else if (k === 'findQuery') {
        this.findQuery = el.value;
        this.render();
      }
    });

    this.root.addEventListener('keydown', (e) => {
      const el = e.target as HTMLElement | null;
      if (el?.dataset.input === 'draft' && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
        if (this.snap && !this.snap.busy) {
          e.preventDefault();
          void this.sendDraft();
        }
      } else if (el?.dataset.input === 'fileQuery' && e.key === 'Enter') {
        e.preventDefault();
        void this.loadFiles();
      } else if (e.key === 'Escape' && this.modal) {
        this.modal = null;
        this.render();
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        this.modal = { kind: 'find' };
        this.render();
      }
    });
  }

  private async sendDraft() {
    const text = this.draftText.trim();
    if (!text || !this.snap || this.snap.busy) return;
    if (!this.snap.configured) {
      this.tab = 'settings';
      this.render();
      return;
    }
    await this.act({ action: 'send', text }, () => {
      this.draftText = '';
      this.dirtyDraft = false;
    });
  }

  private async handleAction(act: string, el: HTMLElement) {
    const s = this.snap;
    switch (act) {
      case 'save-key': {
        const val = this.keyInput.trim();
        await this.act({ action: 'key', value: val, save: this.saveKey }, () => {
          this.keyInput = '';
          this.saveKey = false;
          this.toast('密钥格式已识别，首次发送时由服务端验证');
        });
        break;
      }
      case 'clear-key':
        await this.act({ action: 'key', value: '', save: false }, () => this.toast('已清除密钥'));
        break;
      case 'new-chat':
        await this.act({ action: 'new' }, () => {
          this.tab = 'chat';
          this.draftText = '';
        });
        break;
      case 'send':
        if (s?.busy) {
          await this.act({ action: 'interrupt' });
        } else {
          await this.sendDraft();
        }
        break;
      case 'retry-last':
        if (s?.lastPrompt && !s.busy) {
          await this.act({ action: 'send', text: s.lastPrompt });
        }
        break;
      case 'pick-folder':
        await this.pickFolderNative();
        break;
      case 'browse-dirs':
        await this.openDirBrowser(el.dataset.path || s?.project || '');
        break;
      case 'choose-dir': {
        const path = el.dataset.path || '';
        this.modal = null;
        await this.act({ action: 'workspace', path, sessionId: 'antigravity' });
        if (this.tab === 'files') void this.loadFiles();
        if (this.tab === 'git') void this.loadGit();
        break;
      }
      case 'detach-project':
        await this.act({ action: 'detach_project' });
        break;
      case 'use-staged-draft':
        if (s?.draft) {
          this.draftText = this.draftText ? `${this.draftText}\n\n${s.draft}` : s.draft;
          this.scheduleSaveDraft();
          await this.act({ action: 'clear_draft', draftId: s.draftId });
          this.tab = 'chat';
        }
        break;
      case 'drop-staged-draft':
        if (s?.draftId) await this.act({ action: 'clear_draft', draftId: s.draftId });
        break;
      case 'toggle-fav':
        if (s && s.model !== 'auto') await this.act({ action: 'favorite', model: s.model });
        break;
      case 'approve':
        if (s?.approval) {
          await this.act({
            action: 'decide',
            approvalId: s.approval.id,
            allow: true,
            answer: this.approvalAnswer,
          }, () => { this.approvalAnswer = ''; });
        }
        break;
      case 'reject':
        if (s?.approval) {
          await this.act({ action: 'decide', approvalId: s.approval.id, allow: false, answer: '' });
        }
        break;
      case 'open-yolo':
        this.modal = { kind: 'yolo' };
        this.render();
        break;
      case 'confirm-yolo':
        this.modal = null;
        await this.act({ action: 'enable_yolo', confirmed: true });
        break;
      case 'open-undo':
        this.modal = { kind: 'undo' };
        this.render();
        break;
      case 'confirm-undo':
        if (s?.undo) {
          this.modal = null;
          await this.act({ action: 'undo_edit', editId: s.undo.id, confirmed: true }, () => {
            this.toast('已撤销最近一次文本替换');
          });
        }
        break;
      case 'close-modal':
        this.modal = null;
        this.render();
        break;
      case 'open-find':
        this.modal = { kind: 'find' };
        this.render();
        break;
      case 'open-templates':
        this.modal = { kind: 'templates' };
        this.render();
        break;
      case 'use-template': {
        const text = el.dataset.text || '';
        this.draftText = this.draftText ? `${this.draftText}\n\n${text}` : text;
        this.scheduleSaveDraft();
        this.modal = null;
        this.tab = 'chat';
        this.render();
        break;
      }
      case 'add-template': {
        const name = (this.root.querySelector<HTMLInputElement>('#tpl-name')?.value || '').trim();
        const text = (this.root.querySelector<HTMLTextAreaElement>('#tpl-text')?.value || '').trim();
        await this.act({ action: 'template_save', name, text }, () => this.toast('已保存模板'));
        break;
      }
      case 'del-template':
        await this.act({ action: 'template_delete', id: el.dataset.id || '' });
        break;
      case 'starter':
        this.draftText = el.dataset.prompt || '';
        this.scheduleSaveDraft();
        this.render();
        break;
      case 'resume':
        await this.act({ action: 'resume', conversationId: el.dataset.id || '' }, () => {
          this.tab = 'chat';
        });
        break;
      case 'pin':
        await this.act({ action: 'pin', conversationId: el.dataset.id || '' });
        break;
      case 'open-rename':
        this.modal = { kind: 'rename', id: el.dataset.id || '', title: el.dataset.title || '' };
        this.render();
        break;
      case 'confirm-rename': {
        const id = el.dataset.id || '';
        const title = (this.root.querySelector<HTMLInputElement>('#rename-val')?.value || '').trim();
        this.modal = null;
        await this.act({ action: 'rename', conversationId: id, title });
        break;
      }
      case 'open-delete':
        this.modal = { kind: 'delete', id: el.dataset.id || '', title: el.dataset.title || '' };
        this.render();
        break;
      case 'confirm-delete': {
        const id = el.dataset.id || '';
        this.modal = null;
        await this.act({ action: 'delete', conversationId: id }, () => this.toast('已删除会话'));
        break;
      }
      case 'export-md': {
        const id = el.dataset.id || s?.conversationId || '';
        const reply = await this.bridge.mutate(this.bound({ action: 'export_markdown', conversationId: id }));
        if (reply.ok && typeof reply.markdown === 'string') {
          this.copyText(reply.markdown);
          this.toast(`已复制 Markdown（${reply.filename}）`);
        }
        break;
      }
      case 'import-list': {
        const reply = await this.bridge.mutate(this.bound({ action: 'import_list' }));
        if (reply.ok) {
          this.modal = {
            kind: 'import',
            items: (reply.items as { index: number; id: string; title: string; source: string; updated: number; count: number; preview: string }[]) || [],
          };
          this.render();
        } else {
          this.errorMsg = reply.error || '未能读取 Qwen Code 会话。';
          this.render();
        }
        break;
      }
      case 'import-run':
        this.modal = null;
        await this.act({ action: 'import_run', index: Number(el.dataset.index || 0) }, () => {
          this.tab = 'chat';
          this.toast('已导入会话副本');
        });
        break;
      case 'msg-copy': {
        const idx = Number(el.dataset.idx);
        const msg = s?.messages.find((m) => m.index === idx);
        if (msg) this.copyText(msg.text);
        break;
      }
      case 'msg-quote': {
        const idx = Number(el.dataset.idx);
        const msg = s?.messages.find((m) => m.index === idx);
        if (msg) {
          const quoted = msg.text.split('\n').map((l) => `> ${l}`).join('\n');
          this.draftText = this.draftText ? `${this.draftText}\n\n${quoted}\n\n` : `${quoted}\n\n`;
          this.scheduleSaveDraft();
          this.tab = 'chat';
          this.render();
        }
        break;
      }
      case 'msg-branch': {
        const idx = Number(el.dataset.idx);
        const msg = s?.messages.find((m) => m.index === idx);
        if (msg) {
          this.modal = { kind: 'branch', index: idx, role: msg.role, preview: msg.text.slice(0, 180) };
          this.render();
        }
        break;
      }
      case 'confirm-branch': {
        const idx = Number(el.dataset.index);
        if (s) {
          this.modal = null;
          await this.act({ action: 'fork', index: idx, expectedVersion: s.version }, () => {
            this.tab = 'chat';
            this.toast('已创建独立分支');
          });
        }
        break;
      }
      case 'msg-attach-agy': {
        const idx = Number(el.dataset.idx);
        const msg = s?.messages.find((m) => m.index === idx);
        if (msg) {
          const ok = await this.bridge.attachContext('Light QwenCloud 回复', `来自 ${s?.model || 'Qwen'}`, msg.text);
          this.toast(ok ? '已附加到 Antigravity 下一条消息' : '当前视图不支持附加上下文');
        }
        break;
      }
      case 'msg-send-agy':
      case 'msg-new-agy': {
        const idx = Number(el.dataset.idx);
        const msg = s?.messages.find((m) => m.index === idx);
        if (msg) {
          const ok = await this.bridge.sendMessage(msg.text, act === 'msg-new-agy');
          this.toast(ok ? (act === 'msg-new-agy' ? '已新建 Antigravity 会话' : '已发送到 Antigravity 对话') : '当前视图不支持发送消息');
        }
        break;
      }
      case 'search-files':
        await this.loadFiles();
        break;
      case 'preview-file':
        await this.openFilePreview(el.dataset.path || '');
        break;
      case 'excerpt-add': {
        if (!this.filePreview) break;
        const first = Number(this.root.querySelector<HTMLInputElement>('#exc-first')?.value || 1);
        const last = Number(this.root.querySelector<HTMLInputElement>('#exc-last')?.value || this.filePreview.last);
        const reply = await this.bridge.mutate(this.bound({
          action: 'file_excerpt',
          path: this.filePreview.path,
          first,
          last,
          draft: this.draftText,
        }));
        if (reply.ok && typeof reply.text === 'string') {
          this.draftText = reply.text;
          this.scheduleSaveDraft();
          this.tab = 'chat';
          this.toast('已引用到草稿');
        } else {
          this.errorMsg = reply.error || '引用失败。';
          this.render();
        }
        break;
      }
      case 'refresh-git':
        await this.loadGit(this.gitData.selectedFile, this.gitData.staged);
        break;
      case 'git-file':
        await this.loadGit(el.dataset.path || '', this.gitData.staged);
        break;
      case 'save-usage': {
        const usedRaw = (this.root.querySelector<HTMLInputElement>('#u-used')?.value || '').trim().replace(/,/g, '');
        const limit = Number(this.root.querySelector<HTMLInputElement>('#u-limit')?.value || 200000);
        const maxRounds = Number(this.root.querySelector<HTMLInputElement>('#u-rounds')?.value || 12);
        const maxOutput = Number(this.root.querySelector<HTMLInputElement>('#u-output')?.value || 8192);
        const tokenStop = Number(this.root.querySelector<HTMLInputElement>('#u-stop')?.value || 0);
        const creditUsed = usedRaw === '' ? null : Number(usedRaw);
        await this.act({ action: 'configure', creditUsed, creditLimit: limit, maxRounds, maxOutput, tokenStop }, () => {
          this.toast('已保存用量与限额设置');
        });
        break;
      }
      case 'save-advanced': {
        const timeout = Number(this.root.querySelector<HTMLInputElement>('#s-timeout')?.value || 120);
        const custom = this.root.querySelector<HTMLTextAreaElement>('#s-custom')?.value || '';
        const loadInst = Boolean(this.root.querySelector<HTMLInputElement>('#s-load-inst')?.checked);
        await this.act({
          action: 'configure',
          commandTimeoutSecs: timeout,
          customInstructions: custom,
          loadProjectInstructions: loadInst,
        }, () => this.toast('已保存高级设置'));
        break;
      }
      case 'reconnect':
        await this.act({ action: 'reconnect' });
        break;
      case 'dismiss-error':
        this.errorMsg = '';
        this.render();
        break;
      case 'open-url':
        if (el.dataset.url) void this.bridge.openLink(el.dataset.url);
        break;
    }
  }

  private render() {
    if (this.composing) {
      this.pendingRender = true;
      return;
    }
    this.pendingRender = false;
    this.codeBlocks = [];
    const s = this.snap;
    const activeEl = document.activeElement as HTMLElement | null;
    const focusAttr = activeEl?.dataset.input || activeEl?.id || '';
    const selStart = activeEl && 'selectionStart' in activeEl ? (activeEl as HTMLTextAreaElement).selectionStart : null;
    const selEnd = activeEl && 'selectionEnd' in activeEl ? (activeEl as HTMLTextAreaElement).selectionEnd : null;

    if (!s) {
      this.root.innerHTML = `
        <div class="lqc-main">
          <div class="lqc-welcome">
            ${__LQC_LOGO__}
            <h2>Light QwenCloud</h2>
            <p>${this.errorMsg ? esc(this.errorMsg) : '正在连接本机 Rust 引擎…'}</p>
            ${this.errorMsg ? '<button type="button" class="lqc-btn primary" data-act="reconnect">重试连接</button>' : ''}
          </div>
        </div>`;
      return;
    }

    const dotClass = s.mode === 'Yolo' ? 'yolo' : s.busy ? 'busy' : s.configured ? 'ok' : '';
    const canAttach = this.bridge.canAttachContext();
    const canMsg = this.bridge.canMessage();
    const undoCount = s.undoCount ?? (s.undo ? 1 : 0);

    const railHtml = `
      <aside class="lqc-rail">
        <div class="lqc-rail-head">
          <span class="lqc-logo-wrap">${__LQC_LOGO__}</span>
          <strong style="flex:1;font-size:13.5px">Light QwenCloud</strong>
          <button type="button" class="lqc-btn sm primary" data-act="new-chat" ${s.busy ? 'disabled' : ''}>+ 新对话</button>
        </div>
        <div class="lqc-rail-body">
          <button type="button" class="lqc-btn" style="width:100%;justify-content:flex-start" data-act="pick-folder" ${s.busy ? 'disabled' : ''}>
            📁 ${esc(baseName(s.project))}
          </button>
          <div class="lqc-row" style="margin:2px 0">
            <button type="button" class="lqc-btn sm" style="flex:1" data-act="import-list" ${s.busy || !s.project ? 'disabled' : ''}>导入 CLI</button>
            <button type="button" class="lqc-btn sm" style="flex:1" data-act="open-templates">模板 (${s.templates?.length ?? 0})</button>
          </div>
          <input class="lqc-input" style="margin:4px 0" data-input="historyFilter" placeholder="搜索会话…" value="${esc(this.historyFilter)}">
          ${this.renderHistoryList(s)}
        </div>
        <div style="padding:8px 10px;border-top:1px solid var(--border);font-size:11px;color:var(--ink-3)">
          <div class="lqc-between">
            <span>${s.configured ? `● ${esc(s.source)}` : '○ 未设置密钥'}</span>
            <button type="button" class="lqc-btn sm ghost" data-tab="settings">设置</button>
          </div>
        </div>
      </aside>`;

    const bodyHtml = (() => {
      switch (this.tab) {
        case 'files': return this.renderFilesTab(s);
        case 'git': return this.renderGitTab(s);
        case 'history': return `<div class="lqc-center-col"><div class="lqc-between"><input class="lqc-input" style="flex:1" data-input="historyFilter" placeholder="搜索标题、摘要或模型…" value="${esc(this.historyFilter)}"><button type="button" class="lqc-btn sm" data-act="import-list" ${!s.project || s.busy ? 'disabled' : ''}>导入 Qwen Code</button></div>${this.renderHistoryList(s)}</div>`;
        case 'usage': return this.renderUsageTab(s);
        case 'settings': return this.renderSettingsTab(s);
        default: return this.renderChatTab(s, canAttach, canMsg);
      }
    })();

    const inspectorHtml = s.project ? `
      <aside class="lqc-inspector-inline">
        <div class="lqc-rail-head">
          <strong style="flex:1;font-size:12.5px">工作区速览</strong>
          <button type="button" class="lqc-btn sm ghost" data-act="refresh-git">刷新</button>
        </div>
        <div class="lqc-rail-body">
          ${s.git ? `
            <div class="lqc-stat">
              <span>Git 分支</span>
              <strong style="font-size:13px">${esc(s.git.branch || 'HEAD')} ${s.git.dirty ? '<em style="color:var(--warn)">*</em>' : ''}</strong>
              <span style="margin-top:3px">暂存 ${s.git.staged} · 未暂存 ${s.git.unstaged} · 未跟踪 ${s.git.untracked}</span>
            </div>` : '<div class="lqc-muted">当前目录未检测到 Git 仓库</div>'}
          ${s.projectInstructions ? `<div class="lqc-stat"><span>项目规则</span><strong style="font-size:12.5px">${esc(s.projectInstructions.source)}</strong><span>${fmtNum(s.projectInstructions.bytes)} 字节${s.loadProjectInstructions ? ' · 已启用' : ' · 已停用'}</span></div>` : ''}
          <div class="lqc-stat">
            <span>本次会话用量</span>
            <strong style="font-size:14px">${fmtNum(s.usage.input + s.usage.output)} tok</strong>
            <span>输入 ${fmtNum(s.usage.input)} · 缓存 ${fmtNum(s.usage.cached ?? 0)} · 输出 ${fmtNum(s.usage.output)}</span>
          </div>
          ${s.turnReport ? `<div class="lqc-stat"><span>上轮统计</span><div style="white-space:pre-line;font-size:11px;color:var(--ink-2);margin-top:3px">${esc(s.turnReport)}</div></div>` : ''}
        </div>
      </aside>` : '';

    this.root.innerHTML = `
      <div class="lqc-shell ${s.project ? 'has-inspector' : ''}">
        ${railHtml}
        <main class="lqc-main">
          <header class="lqc-header">
            <span class="lqc-logo-wrap">${__LQC_LOGO__}</span>
            <div class="lqc-title-box">
              <strong>${esc(s.title)}</strong>
              <div class="lqc-status-line">
                <span class="lqc-dot ${dotClass}"></span>
                <span>${esc(s.status)}</span>
                ${s.mode === 'Yolo' ? '<span class="lqc-badge bad">YOLO</span>' : s.mode === 'AutoRead' ? '<span class="lqc-badge warn">读自动</span>' : ''}
                ${s.share ? '<span class="lqc-badge good">已共享</span>' : ''}
              </div>
            </div>
            ${undoCount > 0 && !s.busy ? `<button type="button" class="lqc-btn sm quiet" data-act="open-undo">撤销 (${undoCount})</button>` : ''}
            <button type="button" class="lqc-btn sm ghost" data-act="open-find" title="搜索当前对话 (⌘F)">查找</button>
            <button type="button" class="lqc-btn sm" data-act="new-chat" ${s.busy ? 'disabled' : ''}>新对话</button>
          </header>

          <nav class="lqc-tabs">
            ${(['chat', 'files', 'git', 'history', 'usage', 'settings'] as Tab[]).map((t) => {
              const label = { chat: '对话', files: '文件', git: 'Git', history: '历史', usage: '用量', settings: '设置' }[t];
              return `<button type="button" class="lqc-tab ${this.tab === t ? 'active' : ''}" data-tab="${t}">${label}</button>`;
            }).join('')}
          </nav>

          <div class="lqc-ws-bar">
            <span class="lqc-ws-path" title="${esc(s.project || '无绑定项目')}">${s.project ? `📁 ${esc(s.project)}` : '无项目 · 仅对话或点击选择'}</span>
            ${s.git?.branch ? `<span class="lqc-badge ${s.git.dirty ? 'warn' : 'good'}">⎇ ${esc(s.git.branch)}${s.git.dirty ? '*' : ''}</span>` : ''}
            ${s.projectInstructions && s.loadProjectInstructions ? `<span class="lqc-badge accent">${esc(s.projectInstructions.source)}</span>` : ''}
            <button type="button" class="lqc-btn sm" data-act="pick-folder" ${s.busy ? 'disabled' : ''}>切换</button>
            <button type="button" class="lqc-btn sm ghost" data-act="browse-dirs" ${s.busy ? 'disabled' : ''}>浏览</button>
          </div>

          ${this.errorMsg ? `<div class="lqc-banner error"><span>${esc(this.errorMsg)}</span><button type="button" class="lqc-btn sm ghost" data-act="dismiss-error">×</button></div>` : ''}
          ${this.toastMsg ? `<div class="lqc-banner info"><span>${esc(this.toastMsg)}</span></div>` : ''}
          ${s.draft ? `<div class="lqc-banner warn"><span>收到 Antigravity 草稿：${esc(s.draft.slice(0, 100))}${s.draft.length > 100 ? '…' : ''}</span><button type="button" class="lqc-btn sm primary" data-act="use-staged-draft">填入输入框</button><button type="button" class="lqc-btn sm ghost" data-act="drop-staged-draft">放弃</button></div>` : ''}

          <div class="lqc-body">${bodyHtml}</div>

          ${this.tab === 'chat' ? this.renderComposer(s) : ''}
        </main>
        ${inspectorHtml}
      </div>
      ${this.renderModal(s)}
    `;

    // Restore input focus & cursor across reactive re-renders.
    if (focusAttr) {
      const target =
        this.root.querySelector<HTMLInputElement | HTMLTextAreaElement>(`[data-input="${focusAttr}"]`) ||
        this.root.querySelector<HTMLInputElement | HTMLTextAreaElement>(`#${focusAttr}`);
      if (target) {
        target.focus();
        if (selStart !== null && selEnd !== null && target.setSelectionRange) {
          try { target.setSelectionRange(selStart, selEnd); } catch { /* ignore */ }
        }
      }
    }
  }

  private renderChatTab(s: Snapshot, canAttach: boolean, canMsg: boolean): string {
    if (s.messages.length === 0) {
      if (!s.configured) {
        return `<div class="lqc-welcome">
          ${__LQC_LOGO__}
          <h2>连接 QwenCloud</h2>
          <p>粘贴新加坡区 Individual Token Plan 专属密钥（支持 sk-sp- / sk-spd-）。密钥不会发送给模型或主聊天。</p>
          <div class="lqc-key-box">
            <input type="password" data-input="key" placeholder="sk-sp-… 或 sk-spd-…" value="${esc(this.keyInput)}">
            <button type="button" class="lqc-btn primary" data-act="save-key">使用密钥</button>
          </div>
          <div class="lqc-between" style="width:100%;font-size:11.5px;color:var(--ink-3)">
            ${s.canPersistKey ? `<label><input type="checkbox" data-bind="saveKey" ${this.saveKey ? 'checked' : ''}> 保存到系统钥匙串 / 本机加密（隔离账户）</label>` : '<span>仅在本次运行保存在内存中</span>'}
            <button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${KEY_PAGE}">获取专属密钥 ↗</button>
          </div>
        </div>`;
      }
      if (!s.project && s.mode !== 'Chat') {
        return `<div class="lqc-welcome">
          ${__LQC_LOGO__}
          <h2>选择一个项目</h2>
          <p>选择可信任的本机目录开始协作编程，或切换到仅对话模式。</p>
          <div class="lqc-row">
            <button type="button" class="lqc-btn primary" data-act="pick-folder">选择项目文件夹</button>
            <button type="button" class="lqc-btn" data-act="browse-dirs">目录浏览器</button>
            <button type="button" class="lqc-btn" data-act="detach-project">仅对话</button>
          </div>
        </div>`;
      }
      const starters = s.mode === 'Chat'
        ? [
            ['解释代码', '请逐步解释下面这段代码的行为与边界情况。\n\n'],
            ['设计算法', '根据以下需求设计算法并分析复杂度。\n\n'],
            ['分析报错', '分析以下报错并给出最小修复方案。\n\n'],
          ]
        : [
            ['了解项目', '请先查看项目结构，说明主要入口、技术栈和运行方式。只读分析，不要改动文件。'],
            ['审查 Git 改动', '请使用 git_inspect 查看当前改动，列出问题、文件位置和修复建议。先不要修改文件。'],
            ['补充测试', '请查看测试目录并指出缺少覆盖的关键行为，先给出测试方案。'],
          ];
      return `<div class="lqc-welcome">
        ${__LQC_LOGO__}
        <h2>今天想做点什么？</h2>
        <p>${s.mode === 'AutoRead' ? '读自动 · 写确认模式：自动查看文件与 Git，改动前逐项审批。' : '选择下方起点，或直接输入任务。'}</p>
        <div class="lqc-starter-grid">
          ${starters.map(([label, prompt]) => `<button type="button" class="lqc-btn" style="height:36px" data-act="starter" data-prompt="${esc(prompt)}">${esc(label)}</button>`).join('')}
        </div>
      </div>`;
    }

    const parts: string[] = ['<div class="lqc-center-col">'];
    s.messages.forEach((m, i) => {
      const idx = m.index ?? i;
      if (m.role === 'user') {
        parts.push(`<div class="lqc-msg user">
          <div class="lqc-bubble-user">${esc(m.text)}</div>
          <div class="lqc-msg-actions">
            <span class="lqc-muted">${fmtTime(m.at)}</span>
            ${m.index !== undefined ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-branch" data-idx="${idx}">编辑分支</button>` : ''}
            <button type="button" class="lqc-btn sm ghost" data-act="msg-copy" data-idx="${idx}">复制</button>
          </div>
        </div>`);
      } else if (m.role === 'assistant') {
        const reasoningHtml = m.reasoning
          ? `<details class="lqc-reasoning"><summary>思考过程 · ${m.reasoning.length} 字</summary><pre>${esc(m.reasoning)}</pre></details>`
          : '';
        parts.push(`<div class="lqc-msg-asst">
          <div class="lqc-msg-head"><strong>QwenCloud</strong><span>${fmtTime(m.at)}</span></div>
          ${reasoningHtml}
          ${renderMarkdown(m.text, Boolean(s.project), this.codeBlocks)}
          <div class="lqc-msg-actions">
            ${canAttach ? `<button type="button" class="lqc-btn sm quiet" data-act="msg-attach-agy" data-idx="${idx}">附加到 Antigravity</button>` : ''}
            ${canMsg ? `<button type="button" class="lqc-btn sm" data-act="msg-send-agy" data-idx="${idx}">发到对话</button>` : ''}
            ${canMsg ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-new-agy" data-idx="${idx}">新会话</button>` : ''}
            <button type="button" class="lqc-btn sm ghost" data-act="msg-quote" data-idx="${idx}">引用</button>
            ${m.index !== undefined ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-branch" data-idx="${idx}">分支</button>` : ''}
            <button type="button" class="lqc-btn sm ghost" data-act="msg-copy" data-idx="${idx}">复制</button>
          </div>
        </div>`);
      } else if (m.role === 'tool') {
        const isBad = m.text.startsWith('已拒绝') || m.text.startsWith('未完成') || m.text.startsWith('已阻止');
        parts.push(`<details class="lqc-tool-card ${isBad ? 'bad' : ''}">
          <summary><span>${esc(m.text)}</span><span class="lqc-muted">${m.detail ? '展开' : '无输出'}</span></summary>
          ${m.detail ? `<pre>${esc(m.detail)}</pre>` : ''}
        </details>`);
      } else {
        const neutral = m.text.includes('已停止') || m.text.includes('中止');
        const canRetry = !s.busy && i === s.messages.length - 1 && Boolean(s.lastPrompt);
        parts.push(`<div class="lqc-notice ${neutral ? 'neutral' : ''}">
          <span>${esc(m.text)}</span>
          ${canRetry ? '<button type="button" class="lqc-btn sm" data-act="retry-last">重试上条</button>' : ''}
        </div>`);
      }
    });

    if (s.approval) {
      const a = s.approval;
      const isDiff = ['replace_text', 'multi_replace_text', 'undo_edit'].includes(a.tool);
      parts.push(`<div class="lqc-card ${a.can_run ? 'danger' : ''}">
        <div class="lqc-between"><strong>${esc(a.label)}</strong><span class="lqc-badge warn">${a.question ? '等待回答' : '等待确认'}</span></div>
        ${isDiff ? `<div class="lqc-diff-box">${renderDiffLines(a.preview)}</div>` : `<pre style="margin:0;white-space:pre-wrap;font-family:var(--mono);font-size:11.5px;max-height:200px;overflow:auto;background:var(--bg-2);padding:8px;border-radius:7px">${esc(a.preview)}</pre>`}
        ${a.question ? `<textarea class="lqc-input" data-input="approvalAnswer" rows="2" placeholder="输入你的回答…">${esc(this.approvalAnswer)}</textarea>` : ''}
        ${a.can_run ? '<div class="lqc-muted" style="color:var(--bad)">命令以当前用户权限运行，可访问项目外文件和网络。</div>' : ''}
        <div class="lqc-between">
          <button type="button" class="lqc-btn sm ghost" data-act="send">停止本轮</button>
          <div class="lqc-row">
            <button type="button" class="lqc-btn sm" data-act="reject">拒绝</button>
            <button type="button" class="lqc-btn sm primary" data-act="approve">${a.question ? '提交回答' : '仅允许这次'}</button>
          </div>
        </div>
      </div>`);
    }

    if (s.busy && (!s.messages.length || s.messages[s.messages.length - 1].role !== 'assistant')) {
      parts.push(`<div class="lqc-muted">● ${esc(s.status)}…</div>`);
    }
    parts.push('</div>');
    return parts.join('');
  }

  private renderComposer(s: Snapshot): string {
    const isFav = s.favorites.includes(s.model);
    const filter = this.modelFilter.trim().toLowerCase();
    const matchModels = s.models.filter((m) => !filter || m.toLowerCase().includes(filter));
    const favs = matchModels.filter((m) => s.favorites.includes(m));
    const qwen = matchModels.filter((m) => m.startsWith('qwen') && !s.favorites.includes(m));
    const glm = matchModels.filter((m) => m.startsWith('glm') && !s.favorites.includes(m));
    const ds = matchModels.filter((m) => m.startsWith('deepseek') && !s.favorites.includes(m));
    const optGroup = (label: string, list: string[]) =>
      list.length ? `<optgroup label="${label}">${list.map((m) => `<option value="${esc(m)}" ${s.model === m ? 'selected' : ''}>${esc(m)}</option>`).join('')}</optgroup>` : '';

    const modeCls = s.mode === 'Yolo' ? 'yolo' : s.mode === 'AutoRead' ? 'autoread' : '';
    const est = s.context.estTokens ?? Math.floor(s.context.bytes / 3);

    return `<div class="lqc-composer-wrap">
      <div class="lqc-composer">
        <textarea data-input="draft" placeholder="${s.busy ? '可先起草下一条消息…' : '输入任务，Enter 发送，Shift+Enter 换行…'}">${esc(this.draftText)}</textarea>
        <div class="lqc-composer-bar">
          <select class="lqc-select" data-bind="model" ${s.busy ? 'disabled' : ''} title="选择模型">
            ${matchModels.includes('auto') ? `<option value="auto" ${s.model === 'auto' ? 'selected' : ''}>Auto（平台路由）</option>` : ''}
            ${optGroup('已收藏', favs)}
            ${optGroup('Qwen', qwen)}
            ${optGroup('GLM', glm)}
            ${optGroup('DeepSeek', ds)}
          </select>
          ${s.model !== 'auto' ? `<button type="button" class="lqc-btn sm icon ghost" data-act="toggle-fav" title="${isFav ? '取消收藏' : '收藏模型'}">${isFav ? '★' : '☆'}</button>` : ''}
          <select class="lqc-select ${modeCls}" data-bind="mode" ${s.busy ? 'disabled' : ''} title="项目权限模式">
            ${(['Chat', 'Read', 'AutoRead', 'Review', 'Yolo'] as Snapshot['mode'][]).map((m) => `<option value="${m}" ${s.mode === m ? 'selected' : ''}>${modeLabel(m)}</option>`).join('')}
          </select>
          <select class="lqc-select" data-bind="thinking" ${s.busy || s.model === 'auto' ? 'disabled' : ''} title="${esc(s.thinkingHint)}">
            ${s.thinkingOptions.map((o) => `<option value="${esc(o.value)}" ${s.thinking === o.value ? 'selected' : ''}>${esc(o.label)}</option>`).join('')}
          </select>
          <select class="lqc-select" data-bind="scope" ${s.busy ? 'disabled' : ''} title="带入的历史范围">
            ${(['All', 'Recent12', 'Recent8', 'Recent4', 'Current'] as Snapshot['scope'][]).map((sc) => `<option value="${sc}" ${s.scope === sc ? 'selected' : ''}>${scopeLabel(sc)}</option>`).join('')}
          </select>
          <button type="button" class="lqc-btn sm ghost" data-tab="files" ${!s.project ? 'disabled' : ''} title="引用项目文件">引用</button>
          <button type="button" class="lqc-btn sm ghost" data-act="open-templates" title="快捷模板">模板</button>
          <button type="button" class="lqc-send-btn ${s.busy ? 'stop' : ''}" data-act="send" title="${s.busy ? '停止' : '发送'}">${s.busy ? '■' : '↑'}</button>
        </div>
      </div>
      <div class="lqc-composer-foot">
        <span>${fmtNum(s.usage.input + s.usage.output)} tok · ${s.usage.requests} 次请求 · 上文 ${s.context.included}/${s.context.available}（~${fmtNum(est)} tok）</span>
        <label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer">
          <input type="checkbox" data-bind="share" ${s.share ? 'checked' : ''}>
          <span>共享正文给 Antigravity</span>
        </label>
      </div>
    </div>`;
  }

  private renderHistoryList(s: Snapshot): string {
    const q = this.historyFilter.trim().toLowerCase();
    const list = s.history.filter(
      (h) => !q || h.title.toLowerCase().includes(q) || h.snippet.toLowerCase().includes(q) || h.model.toLowerCase().includes(q),
    );
    if (!list.length) return '<div class="lqc-muted" style="padding:8px">暂无匹配会话</div>';
    return list.map((h) => `
      <div class="lqc-list-item ${h.id === s.conversationId ? 'active' : ''}">
        <button type="button" style="text-align:left;width:100%" data-act="resume" data-id="${esc(h.id)}">
          <strong>${h.pinned ? '📌 ' : ''}${esc(h.title)}</strong><br>
          <small>${esc(h.model)} · ${fmtNum(h.total)} tok · ${fmtTime(h.updated)}</small>
        </button>
        <div class="lqc-row" style="margin-top:3px">
          <button type="button" class="lqc-btn sm ghost" data-act="pin" data-id="${esc(h.id)}">${h.pinned ? '取消置顶' : '置顶'}</button>
          <button type="button" class="lqc-btn sm ghost" data-act="open-rename" data-id="${esc(h.id)}" data-title="${esc(h.title)}">改名</button>
          <button type="button" class="lqc-btn sm ghost" data-act="export-md" data-id="${esc(h.id)}">导出</button>
          <button type="button" class="lqc-btn sm ghost" style="color:var(--bad)" data-act="open-delete" data-id="${esc(h.id)}" data-title="${esc(h.title)}">删除</button>
        </div>
      </div>`).join('');
  }

  private renderFilesTab(s: Snapshot): string {
    if (!s.project) return '<div class="lqc-muted">请先选择项目文件夹。</div>';
    const preview = this.filePreview;
    return `<div class="lqc-center-col">
      <div class="lqc-row">
        <input class="lqc-input" style="flex:1" data-input="fileQuery" placeholder="搜索文件名或 glob（例如 *.rs、src/）" value="${esc(this.fileQuery)}">
        <button type="button" class="lqc-btn primary" data-act="search-files">查找</button>
      </div>
      ${preview ? `<div class="lqc-card">
        <div class="lqc-between">
          <strong style="font-family:var(--mono);font-size:12px">${esc(preview.path)}（共 ${preview.totalLines} 行）</strong>
          <button type="button" class="lqc-btn sm ghost" data-open-file="${esc(preview.path)}">在 Antigravity 打开 ↗</button>
        </div>
        <div class="lqc-row">
          <label class="lqc-muted">起始行 <input id="exc-first" class="lqc-input" type="number" min="1" max="${preview.totalLines}" value="${preview.first}" style="width:74px"></label>
          <label class="lqc-muted">结束行 <input id="exc-last" class="lqc-input" type="number" min="1" max="${preview.totalLines}" value="${preview.last}" style="width:74px"></label>
          <button type="button" class="lqc-btn sm primary" data-act="excerpt-add">加入草稿</button>
        </div>
        <div class="lqc-file-preview">${preview.content.split('\n').map((line, i) => `<div class="lqc-file-line"><b>${preview.first + i}</b><span>${esc(line)}</span></div>`).join('')}</div>
      </div>` : ''}
      <div style="display:flex;flex-direction:column;gap:2px">
        ${this.fileList.map((f) => `<div class="lqc-between" style="padding:3px 6px;border-radius:6px;background:var(--bg-2)">
          <button type="button" style="flex:1;text-align:left;font-family:var(--mono);font-size:11.5px" data-act="preview-file" data-path="${esc(f)}">${esc(f)}</button>
          <button type="button" class="lqc-btn sm ghost" data-open-file="${esc(f)}" title="在 Antigravity 打开">打开</button>
        </div>`).join('') || '<div class="lqc-muted">点击「查找」加载项目文件列表</div>'}
      </div>
    </div>`;
  }

  private renderGitTab(s: Snapshot): string {
    if (!s.project) return '<div class="lqc-muted">请先选择项目文件夹。</div>';
    const g = this.gitData.git ?? s.git;
    return `<div class="lqc-center-col">
      <div class="lqc-between">
        <div>
          <strong>${g ? `分支 ${esc(g.branch || 'HEAD')}` : '未检测到 Git 仓库'}</strong>
          ${g ? `<span class="lqc-muted" style="margin-left:8px">暂存 ${g.staged} · 未暂存 ${g.unstaged} · 未跟踪 ${g.untracked}</span>` : ''}
        </div>
        <div class="lqc-row">
          <label class="lqc-muted"><input type="checkbox" data-bind="gitStaged" ${this.gitData.staged ? 'checked' : ''}> 已暂存</label>
          <button type="button" class="lqc-btn sm" data-act="refresh-git">刷新</button>
        </div>
      </div>
      ${g?.changedFiles?.length ? `<div class="lqc-row">${g.changedFiles.map((f) => `<button type="button" class="lqc-btn sm ${this.gitData.selectedFile === f ? 'primary' : ''}" data-act="git-file" data-path="${esc(f)}">${esc(f)}</button>`).join('')}</div>` : ''}
      ${this.gitData.diff ? `<div class="lqc-diff-box">${renderDiffLines(this.gitData.diff)}</div>` : '<div class="lqc-muted">当前无差异输出。</div>'}
    </div>`;
  }

  private renderUsageTab(s: Snapshot): string {
    const used = s.creditUsed ?? null;
    const limit = s.creditLimit ?? 200000;
    const pct = used !== null ? Math.min(100, (used / Math.max(1, limit)) * 100) : 0;
    return `<div class="lqc-center-col">
      <div class="lqc-stat-grid">
        <div class="lqc-stat"><span>输入 tokens</span><strong>${fmtNum(s.usage.input)}</strong></div>
        <div class="lqc-stat"><span>缓存命中</span><strong>${fmtNum(s.usage.cached ?? 0)}</strong></div>
        <div class="lqc-stat"><span>输出 tokens</span><strong>${fmtNum(s.usage.output)}</strong></div>
        <div class="lqc-stat"><span>请求次数</span><strong>${fmtNum(s.usage.requests)}</strong></div>
      </div>
      ${s.turnReport ? `<div class="lqc-card"><strong>上一轮统计</strong><div style="white-space:pre-line;font-size:12px;color:var(--ink-2)">${esc(s.turnReport)}</div></div>` : ''}
      <div class="lqc-card">
        <div class="lqc-between"><strong>Individual Pro Credits（手动记录）</strong><button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${PLAN_PAGE}">官网用量页 ↗</button></div>
        <div class="lqc-progress"><i class="${pct >= 90 ? 'high' : ''}" style="width:${pct}%"></i></div>
        <div class="lqc-row">
          <label class="lqc-muted" style="flex:1">已用 <input id="u-used" class="lqc-input" value="${used === null ? '' : used}" placeholder="未记录"></label>
          <label class="lqc-muted" style="flex:1">总额度 <input id="u-limit" class="lqc-input" type="number" value="${limit}"></label>
        </div>
        <div class="lqc-row">
          <label class="lqc-muted" style="flex:1">每轮请求上限 <input id="u-rounds" class="lqc-input" type="number" min="1" max="32" value="${s.maxRounds ?? 12}"></label>
          <label class="lqc-muted" style="flex:1">单次输出上限 <input id="u-output" class="lqc-input" type="number" min="256" max="65536" value="${s.maxOutput ?? 8192}"></label>
          <label class="lqc-muted" style="flex:1">会话暂停阈值 <input id="u-stop" class="lqc-input" type="number" min="0" value="${s.tokenStop ?? 0}"></label>
        </div>
        <button type="button" class="lqc-btn primary" data-act="save-usage">保存用量与限额设置</button>
      </div>
    </div>`;
  }

  private renderSettingsTab(s: Snapshot): string {
    return `<div class="lqc-center-col">
      <div class="lqc-card">
        <div class="lqc-between"><strong>Token Plan 专属密钥</strong><span class="lqc-badge ${s.configured ? 'good' : ''}">${esc(s.source)}</span></div>
        <div class="lqc-muted">固定连接新加坡区 Token Plan 端点，仅用于请求头，绝不回传给模型。</div>
        <div class="lqc-key-box">
          <input type="password" data-input="key" placeholder="sk-sp-… 或 sk-spd-…" value="${esc(this.keyInput)}">
          <button type="button" class="lqc-btn primary" data-act="save-key">${s.configured ? '替换' : '使用'}</button>
        </div>
        <div class="lqc-between">
          ${s.canPersistKey ? `<label class="lqc-muted"><input type="checkbox" data-bind="saveKey" ${this.saveKey ? 'checked' : ''}> 保存到隔离系统钥匙串 / DPAPI</label>` : '<span class="lqc-muted">仅本次运行保存在内存</span>'}
          <div class="lqc-row">
            ${s.configured ? '<button type="button" class="lqc-btn sm" data-act="clear-key">清除密钥</button>' : ''}
            <button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${KEY_PAGE}">控制台 ↗</button>
          </div>
        </div>
      </div>

      <div class="lqc-card">
        <strong>项目规则与高级参数</strong>
        <div class="lqc-between">
          <label class="lqc-muted"><input id="s-load-inst" type="checkbox" data-bind="loadInst" ${s.loadProjectInstructions !== false ? 'checked' : ''}> 自动加载项目规则文件（AGENTS.md / GEMINI.md / CLAUDE.md）</label>
          ${s.projectInstructions ? `<span class="lqc-badge accent">${esc(s.projectInstructions.source)}</span>` : ''}
        </div>
        <label class="lqc-muted">命令超时（30–600 秒）<input id="s-timeout" class="lqc-input" type="number" min="30" max="600" value="${s.commandTimeoutSecs ?? 120}" style="width:120px;margin-left:8px"></label>
        <label class="lqc-muted">自定义指令（最多 8 KiB）</label>
        <textarea id="s-custom" class="lqc-input" rows="3" placeholder="例如：优先使用简洁中文回复，改动后列出验证步骤。">${esc(s.customInstructions ?? '')}</textarea>
        <div class="lqc-between">
          <button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${PLAN_DOC}">官方说明 ↗</button>
          <button type="button" class="lqc-btn primary" data-act="save-advanced">保存高级设置</button>
        </div>
      </div>

      <div class="lqc-card">
        <div class="lqc-between"><strong>模型筛选与推理提示</strong><span class="lqc-muted">${s.models.length} 个模型</span></div>
        <input class="lqc-input" data-input="modelFilter" placeholder="筛选底部模型下拉框，例如 Qwen4 / GLM / Flash" value="${esc(this.modelFilter)}">
        <div class="lqc-muted">${esc(s.thinkingHint)}</div>
      </div>

      ${s.projects.length ? `<div class="lqc-card"><strong>最近项目</strong>
        ${s.projects.map((p) => `<button type="button" class="lqc-btn" style="justify-content:flex-start;font-family:var(--mono);font-size:11px" data-act="choose-dir" data-path="${esc(p)}">${esc(p)}</button>`).join('')}
        <button type="button" class="lqc-btn sm ghost" data-act="detach-project">切换为无项目仅对话</button>
      </div>` : ''}
    </div>`;
  }

  private renderModal(s: Snapshot): string {
    const m = this.modal;
    if (!m) return '';
    let content = '';
    if (m.kind === 'yolo') {
      content = `<h3>开启 YOLO 模式？</h3>
        <div class="lqc-muted" style="font-family:var(--mono)">${esc(s.project || '未选择项目')}</div>
        <p style="margin:0;color:var(--bad);font-weight:600">开启后本对话内将自动读写文件与执行命令，不再逐项确认。</p>
        <p style="margin:0" class="lqc-muted">命令使用你的系统权限，可访问项目外文件和网络。新建/切换对话、更换项目或重启后自动恢复为逐项确认。</p>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn danger" data-act="confirm-yolo" ${!s.project ? 'disabled' : ''}>仅本次对话开启 YOLO</button></div>`;
    } else if (m.kind === 'undo' && s.undo) {
      content = `<h3>${esc(s.undo.label)}（剩余 ${s.undoCount ?? 1} 步）</h3>
        <div class="lqc-diff-box">${renderDiffLines(s.undo.preview)}</div>
        <div class="lqc-muted">仅恢复这一次内置文本替换。若磁盘文件已变化将安全中止。</div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn danger" data-act="confirm-undo">确认撤销</button></div>`;
    } else if (m.kind === 'branch') {
      content = `<h3>从此处创建分支</h3>
        <div class="lqc-card"><div class="lqc-muted">${esc(m.role)}</div><div>${esc(m.preview)}</div></div>
        <div class="lqc-muted">原对话保持不变。新分支清空 YOLO、正文共享和工具记录。</div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn primary" data-act="confirm-branch" data-index="${m.index}">创建分支</button></div>`;
    } else if (m.kind === 'dir') {
      content = `<h3>选择本机项目文件夹</h3>
        <div class="lqc-muted" style="font-family:var(--mono);overflow-wrap:anywhere">${esc(m.current)}</div>
        <div class="lqc-row">
          ${m.parent ? `<button type="button" class="lqc-btn sm" data-act="browse-dirs" data-path="${esc(m.parent)}">↑ 上级目录</button>` : ''}
          <button type="button" class="lqc-btn sm primary" data-act="choose-dir" data-path="${esc(m.current)}">选择当前目录</button>
        </div>
        <div style="max-height:260px;overflow-y:auto;display:flex;flex-direction:column;gap:3px">
          ${m.entries.map((e) => `<button type="button" class="lqc-btn" style="justify-content:flex-start" data-act="browse-dirs" data-path="${esc(e.path)}">📁 ${esc(e.name)}</button>`).join('') || '<div class="lqc-muted">无子文件夹</div>'}
        </div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">关闭</button></div>`;
    } else if (m.kind === 'rename') {
      content = `<h3>重命名会话</h3>
        <input id="rename-val" class="lqc-input" maxlength="80" value="${esc(m.title)}">
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn primary" data-act="confirm-rename" data-id="${esc(m.id)}">保存</button></div>`;
    } else if (m.kind === 'delete') {
      content = `<h3>删除本地会话</h3>
        <div>确定删除「${esc(m.title)}」？删除后无法恢复。</div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn danger" data-act="confirm-delete" data-id="${esc(m.id)}">确认删除</button></div>`;
    } else if (m.kind === 'import') {
      content = `<h3>导入 Qwen Code 会话</h3>
        ${m.items.length ? m.items.map((item) => `<div class="lqc-card"><strong>${esc(item.title)}</strong><div class="lqc-muted">${esc(item.source)} · ${fmtTime(item.updated)} · ${item.count} 条</div><div class="lqc-muted">${esc(item.preview.slice(0, 140))}</div><button type="button" class="lqc-btn sm primary" data-act="import-run" data-index="${item.index}">导入并继续</button></div>`).join('') : '<div class="lqc-muted">未找到当前项目对应的 Qwen Code 本地记录。</div>'}
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">关闭</button></div>`;
    } else if (m.kind === 'find') {
      const q = this.findQuery.trim().toLowerCase();
      const hits = s.messages.filter((msg) => !q || msg.text.toLowerCase().includes(q));
      content = `<h3>搜索当前对话</h3>
        <input class="lqc-input" data-input="findQuery" placeholder="输入关键词…" value="${esc(this.findQuery)}">
        <div class="lqc-muted">${hits.length} 条匹配</div>
        <div style="max-height:280px;overflow-y:auto;display:flex;flex-direction:column;gap:5px">
          ${hits.slice(0, 60).map((msg) => `<div class="lqc-card" style="padding:7px 9px"><div class="lqc-muted">${esc(msg.role)} · ${fmtTime(msg.at)}</div><div style="font-size:12px;overflow-wrap:anywhere">${esc(msg.text.slice(0, 180))}</div></div>`).join('')}
        </div>
        <button type="button" class="lqc-btn" data-act="close-modal">关闭</button>`;
    } else if (m.kind === 'templates') {
      const tpls = s.templates ?? [];
      content = `<h3>快捷提示模板</h3>
        ${tpls.map((t) => `<div class="lqc-between" style="padding:5px 8px;border:1px solid var(--border);border-radius:8px"><button type="button" style="flex:1;text-align:left" data-act="use-template" data-text="${esc(t.text)}"><strong>${esc(t.name)}</strong><div class="lqc-muted">${esc(t.text.slice(0, 90))}</div></button><button type="button" class="lqc-btn sm ghost" style="color:var(--bad)" data-act="del-template" data-id="${esc(t.id)}">删除</button></div>`).join('') || '<div class="lqc-muted">尚未保存自定义模板</div>'}
        <div class="lqc-card">
          <input id="tpl-name" class="lqc-input" placeholder="模板名称（如：安全审查）">
          <textarea id="tpl-text" class="lqc-input" rows="2" placeholder="模板正文…"></textarea>
          <button type="button" class="lqc-btn sm primary" data-act="add-template">新增模板</button>
        </div>
        <button type="button" class="lqc-btn" data-act="close-modal">关闭</button>`;
    }
    return `<div class="lqc-modal-backdrop" data-act="close-modal">
      <div class="lqc-modal">${content}</div>
    </div>`;
  }
}

const el = document.getElementById('app');
if (el) new QwenApp(el);
