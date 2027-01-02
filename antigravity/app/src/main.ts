import { HostBridge, type GitInfo, type MessageItem, type Snapshot, type ToolPayload } from './bridge';
import { esc, renderDiffLines, renderGitDiff, renderMarkdown } from './markdown';
import { morphChildren } from './morph';

declare const __LQC_LOGO__: string;

type Tab = 'chat' | 'files' | 'git' | 'history' | 'usage' | 'settings';
type ModalKind =
  | null
  | { kind: 'yolo' }
  | { kind: 'undo' }
  | { kind: 'branch'; index: number; role: string; preview: string }
  | { kind: 'dir'; current: string; parent: string | null; selectable: boolean; more: boolean; entries: { name: string; path: string }[] }
  | { kind: 'rename'; id: string; title: string }
  | { kind: 'delete'; id: string; title: string }
  | { kind: 'import'; items: { index: number; id: string; title: string; source: string; updated: number; count: number; preview: string }[] }
  | { kind: 'find' }
  | { kind: 'templates' }
  | { kind: 'copy'; text: string };

const KEY_PAGE = 'https://home.qwencloud.com/api-keys?region=ap-southeast-1';
const PLAN_PAGE = 'https://home.qwencloud.com/analytics/token-plan/individual?region=ap-southeast-1';
const PLAN_DOC = 'https://docs.qwencloud.com/token-plan/personal/token-plan-personal-overview';

const FIND_KEY = /Mac/.test(navigator.platform) ? '⌘F' : 'Ctrl+F';

/** Settings fields that are saved together. */
const USAGE_FIELDS = ['u-used', 'u-limit', 'u-rounds', 'u-output', 'u-stop'];
const ADVANCED_FIELDS = ['s-timeout', 's-custom'];
/** Actions after which the composer may belong to another conversation. */
const SWITCHING = ['new', 'resume', 'fork', 'workspace', 'detach_project', 'import_run', 'delete'];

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

/** The parser drops one newline right after the tag, so always give it one. */
function textarea(attributes: string, value: string): string {
  return `<textarea ${attributes}>\n${esc(value)}</textarea>`;
}

async function writeClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // Embedded pages often lack this permission. The older command still
    // works right after a click.
  }
  const before = document.activeElement;
  const box = document.createElement('textarea');
  box.value = text;
  box.style.cssText = 'position:fixed;top:0;opacity:0';
  document.body.append(box);
  box.select();
  let done = false;
  try {
    done = document.execCommand('copy');
  } catch {
    // Reported by the return value.
  }
  box.remove();
  if (before instanceof HTMLElement) before.focus();
  return done;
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
  private gitData: { git: GitInfo | null; diff: string; error: string; selectedFile: string; staged: boolean } = {
    git: null,
    diff: '',
    error: '',
    selectedFile: '',
    staged: false,
  };
  private approvalAnswer = '';
  private rejectReason = '';
  /** Text typed into fields that are saved by a button, by element id. */
  private form = new Map<string, string>();
  /** From the last action. Kept until the next one, so it can be read. */
  private errorMsg = '';
  /** From polling. Goes away by itself once the server answers again. */
  private linkError = '';
  private dismissedWarning = '';
  private toastMsg = '';
  private picking = false;
  private sending = false;
  private modal: ModalKind = null;
  private shownModal = '';
  private messageHtml = new Map<string, { key: string; html: string }>();
  private codeBlocks = new Map<string, string>();
  /** Where the reader was when the conversation was last on screen. */
  private chatView: { conversation: string; top: number; atEnd: boolean } | null = null;
  private jumpToEnd = false;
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
      this.linkError = `连接宿主失败：${e instanceof Error ? e.message : String(e)}`;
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
    if (payload.error) this.errorMsg = payload.error;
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
      const error = reply.ok ? '' : reply.error || '无法读取面板状态。';
      const errorChanged = error !== this.linkError;
      this.linkError = error;
      if (reply.ok && reply.snapshot) {
        this.applySnapshot(reply.snapshot);
      } else if (errorChanged) {
        this.render();
      }
    } catch {
      // The host answers with an error once the server has ended. Without a
      // notice the page would go on showing a running turn.
      const error = '与本机服务的连接中断，正在重试。';
      if (this.linkError !== error) {
        this.linkError = error;
        this.render();
      }
    } finally {
      this.polling = false;
    }
  }

  private applySnapshot(next: Snapshot) {
    const prev = this.snap;
    // A poll that was under way during an action can arrive after its reply.
    const instance = (v: Snapshot) => v.version.slice(0, v.version.lastIndexOf('-'));
    if (prev && instance(prev) === instance(next) && next.revision < prev.revision) return;
    this.snap = next;
    if (next.conversationId !== this.lastConversationId) {
      this.lastConversationId = next.conversationId;
      this.draftText = next.savedDraft ?? '';
      this.cancelDraftSave();
      this.messageHtml.clear();
      this.codeBlocks.clear();
    }
    if (next.approval?.id !== prev?.approval?.id) {
      this.approvalAnswer = '';
      this.rejectReason = '';
    }
    if (prev && next.project !== prev.project) {
      this.fileList = [];
      this.filePreview = null;
      this.gitData = { git: null, diff: '', error: '', selectedFile: '', staged: false };
    }
    this.render();
  }

  private bound(payload: Record<string, unknown>): Record<string, unknown> {
    if (!this.snap) return payload;
    const action = String(payload.action || '');
    const out: Record<string, unknown> = { ...payload };
    if (!['state', 'workspace', 'pick_folder', 'reconnect', 'browse_dirs'].includes(action)) {
      out.expectedSessionId = this.snap.sessionId;
      out.expectedConversationId = this.snap.conversationId;
    }
    if (action === 'send' || action === 'retry') {
      out.expectedMode = this.snap.mode;
      out.expectedScope = this.snap.scope;
      out.expectedVersion = this.snap.version;
    }
    return out;
  }

  private async act(payload: Record<string, unknown>, onOk?: (reply: Record<string, unknown>) => void) {
    this.errorMsg = '';
    if (SWITCHING.includes(String(payload.action))) this.flushDraft();
    const reply = await this.bridge.mutate(this.bound(payload));
    if (!reply.ok) {
      this.errorMsg = reply.error || '操作失败。';
      this.render();
      return;
    }
    if (reply.snapshot) {
      this.linkError = '';
      this.applySnapshot(reply.snapshot);
    }
    // After the snapshot, which loads the draft of the new conversation.
    if (typeof reply.editorText === 'string') {
      this.draftText = reply.editorText;
      this.scheduleSaveDraft();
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
    this.cancelDraftSave();
    this.dirtyDraft = true;
    this.saveDraftTimer = window.setTimeout(() => this.flushDraft(), 350);
  }

  private cancelDraftSave() {
    this.dirtyDraft = false;
    if (this.saveDraftTimer !== null) window.clearTimeout(this.saveDraftTimer);
    this.saveDraftTimer = null;
  }

  /** Stores the draft under the conversation it was written in. */
  private flushDraft() {
    if (!this.snap || !this.dirtyDraft) return;
    this.cancelDraftSave();
    void this.bridge.mutate(this.bound({ action: 'save_draft', text: this.draftText }));
  }

  /** Value of a form field: what the user typed, or what is saved. */
  private field(id: string, saved: string | number): string {
    return this.form.get(id) ?? String(saved);
  }

  /** NaN unless the field holds a whole number. The engine ignores others silently. */
  private numberField(id: string, saved: number): number {
    const text = this.field(id, saved).replace(/[,，\s]/g, '');
    return /^\d{1,15}$/.test(text) ? Number(text) : NaN;
  }

  private clearFields(ids: string[]) {
    for (const id of ids) this.form.delete(id);
  }

  private unsavedNote(ids: string[], group: string): string {
    if (!ids.some((id) => this.form.has(id))) return '';
    return `<span class="lqc-row" data-key="unsaved"><span class="lqc-muted">有未保存的修改</span><button type="button" class="lqc-btn sm ghost" data-act="discard-form" data-group="${group}">放弃修改</button></span>`;
  }

  /** The message to show above the page, most recent cause first. */
  private problem(): string {
    const warning = this.snap?.warning ?? '';
    return this.errorMsg || this.linkError || (warning === this.dismissedWarning ? '' : warning);
  }

  private closeModal() {
    this.modal = null;
    this.clearFields(['rename-val', 'tpl-name', 'tpl-text', 'dir-path']);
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
      this.clearFields(['exc-first', 'exc-last']);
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
        error: String(reply.diffError || ''),
        selectedFile: path,
        staged,
      };
    } else {
      this.errorMsg = reply.error || '无法读取 Git 状态。';
    }
    this.render();
  }

  private async openDirBrowser(startPath = '', typed = false) {
    this.errorMsg = '';
    const reply = await this.bridge.mutate({ action: 'browse_dirs', path: startPath, typed });
    if (reply.ok) {
      this.clearFields(['dir-path']);
      this.modal = {
        kind: 'dir',
        current: String(reply.current || ''),
        parent: (reply.parent as string | null) ?? null,
        selectable: reply.selectable !== false,
        more: Boolean(reply.more),
        entries: (reply.entries as { name: string; path: string }[]) || [],
      };
    } else {
      this.errorMsg = reply.error || '无法浏览目录。';
    }
    this.render();
  }

  private async openWorkspace(path: string) {
    await this.act({ action: 'workspace', path, sessionId: 'antigravity' });
    if (this.tab === 'files') void this.loadFiles();
    if (this.tab === 'git') void this.loadGit();
  }

  /** The system window can stay open for minutes, so ask for its result in steps. */
  private async pickFolderNative() {
    if (this.picking) return;
    this.picking = true;
    this.errorMsg = '';
    this.closeModal();
    this.render();
    let reply = await this.bridge.mutate({ action: 'pick_folder', start: true });
    while (this.picking && reply.ok && reply.pending) {
      await new Promise((done) => window.setTimeout(done, 400));
      if (this.picking) reply = await this.bridge.mutate({ action: 'pick_folder' });
    }
    // The user may have gone on with the built-in browser in the meantime.
    if (!this.picking) return;
    this.picking = false;
    this.render();
    if (reply.ok && typeof reply.path === 'string' && reply.path) {
      await this.openWorkspace(reply.path);
    } else if (!reply.ok) {
      await this.openDirBrowser(this.snap?.project || '');
    }
  }

  private async copyText(text: string, done = '已复制到剪贴板') {
    if (await writeClipboard(text)) {
      this.toast(done);
    } else {
      this.modal = { kind: 'copy', text };
      this.render();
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
        void this.copyText(this.codeBlocks.get(target.dataset.copyCode) ?? '');
        return;
      }
      if (target.dataset.attachCode !== undefined) {
        const code = this.codeBlocks.get(target.dataset.attachCode) ?? '';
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
      // Folders and the send button are often double-clicked. The second click
      // would land on what has taken their place: another folder, or "stop".
      if (act && !(e.detail > 1 && target.dataset.once !== undefined)) void this.handleAction(act, target);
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
      } else if (key === 'autoRetry') {
        void this.act({ action: 'configure', autoRetry: (el as HTMLInputElement).checked });
      } else if (key === 'gitStaged') {
        void this.loadGit(this.gitData.selectedFile, (el as HTMLInputElement).checked);
      }
    });

    this.root.addEventListener('input', (e) => {
      const el = e.target as HTMLInputElement | HTMLTextAreaElement | null;
      if (el?.dataset.form !== undefined) {
        const first = !this.form.has(el.id);
        this.form.set(el.id, el.value);
        if (first) this.render();
        return;
      }
      if (!el?.dataset.input) return;
      const k = el.dataset.input;
      if (k === 'draft') {
        this.draftText = el.value;
        this.scheduleSaveDraft();
      } else if (k === 'key') {
        this.keyInput = el.value;
      } else if (k === 'approvalAnswer') {
        this.approvalAnswer = el.value;
      } else if (k === 'rejectReason') {
        this.rejectReason = el.value;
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

    // On the document: nothing in the page has the focus after some clicks.
    document.addEventListener('keydown', (e) => {
      const el = e.target as HTMLElement | null;
      if (el?.dataset.input === 'draft' && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
        if (this.snap && !this.snap.busy) {
          e.preventDefault();
          void this.sendDraft();
        }
      } else if (el?.dataset.input === 'fileQuery' && e.key === 'Enter') {
        e.preventDefault();
        void this.loadFiles();
      } else if (el?.id === 'dir-path' && e.key === 'Enter' && !e.isComposing) {
        e.preventDefault();
        void this.openDirBrowser(this.field('dir-path', ''), true);
      } else if (e.key === 'Escape' && this.modal && !e.isComposing) {
        this.closeModal();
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
    if (!text || !this.snap || this.snap.busy || this.sending) return;
    if (!this.snap.configured) {
      this.tab = 'settings';
      this.render();
      return;
    }
    this.sending = true;
    // Saved after the message, the text would be back as an unsent draft.
    this.cancelDraftSave();
    let sent = false;
    await this.act({ action: 'send', text }, () => {
      sent = true;
      this.jumpToEnd = true;
      // Keep what was typed while the message was on its way.
      if (this.draftText.trim() === text) {
        this.draftText = '';
        this.cancelDraftSave();
      }
    });
    if (!sent) this.scheduleSaveDraft();
    this.sending = false;
  }

  private async handleAction(act: string, el: HTMLElement) {
    const s = this.snap;
    switch (act) {
      case 'save-key': {
        const val = this.keyInput.trim();
        // The server takes an empty key as a request to forget the current one.
        if (!val) {
          this.errorMsg = '请先粘贴密钥。';
          this.render();
          break;
        }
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
        });
        break;
      // Two actions, so that a click on "stop" just as the turn ends can
      // never send the draft.
      case 'stop':
        if (s?.busy) await this.act({ action: 'interrupt' });
        break;
      case 'send':
        await this.sendDraft();
        break;
      case 'retry-last':
        if (s && !s.busy && !this.sending) {
          this.sending = true;
          await this.act({ action: 'retry' }, () => { this.jumpToEnd = true; });
          this.sending = false;
        }
        break;
      case 'pick-folder':
        await this.pickFolderNative();
        break;
      case 'browse-dirs':
        this.picking = false;
        await this.openDirBrowser(el.dataset.path || s?.project || '');
        break;
      case 'go-dir':
        await this.openDirBrowser(this.field('dir-path', ''), true);
        break;
      case 'choose-dir':
        this.closeModal();
        await this.openWorkspace(el.dataset.path || '');
        break;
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
      // The id comes from the card that was clicked, not from the newest one.
      case 'approve':
        await this.act({
          action: 'decide',
          approvalId: el.dataset.id || '',
          allow: true,
          answer: this.approvalAnswer,
        });
        break;
      case 'reject':
        await this.act({
          action: 'decide',
          approvalId: el.dataset.id || '',
          allow: false,
          answer: this.rejectReason.trim(),
        });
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
        this.modal = null;
        await this.act({ action: 'undo_edit', editId: el.dataset.id || '', confirmed: true }, () => {
          this.toast('已撤销最近一次文件修改');
        });
        break;
      case 'close-modal':
        this.closeModal();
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
        const name = this.field('tpl-name', '').trim();
        const text = this.field('tpl-text', '').trim();
        await this.act({ action: 'template_save', name, text }, () => {
          this.clearFields(['tpl-name', 'tpl-text']);
          this.toast('已保存模板');
        });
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
        const title = this.field('rename-val', el.dataset.title || '').trim();
        await this.act({ action: 'rename', conversationId: id, title }, () => this.closeModal());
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
          await this.copyText(reply.markdown, `已复制 Markdown（${reply.filename}）`);
        } else {
          this.errorMsg = reply.error || '导出失败。';
          this.render();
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
        if (msg) await this.copyText(msg.text);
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
          this.root.querySelector<HTMLElement>('[data-input="draft"]')?.focus();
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
        const first = this.numberField('exc-first', this.filePreview.first);
        const last = this.numberField('exc-last', this.filePreview.last);
        if (!(first >= 1 && last >= first)) {
          this.errorMsg = '请填写有效的起始行和结束行。';
          this.render();
          break;
        }
        const reply = await this.bridge.mutate(this.bound({
          action: 'file_excerpt',
          path: this.filePreview.path,
          first,
          last,
          draft: this.draftText,
        }));
        if (reply.ok && typeof reply.text === 'string') {
          this.errorMsg = '';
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
        if (!s) break;
        const noRecord = this.field('u-used', s.creditUsed ?? '').trim() === '';
        const values = {
          creditUsed: noRecord ? null : this.numberField('u-used', s.creditUsed ?? 0),
          creditLimit: this.numberField('u-limit', s.creditLimit ?? 200000),
          maxRounds: this.numberField('u-rounds', s.maxRounds ?? 12),
          maxOutput: this.numberField('u-output', s.maxOutput ?? 8192),
          tokenStop: this.numberField('u-stop', s.tokenStop ?? 0),
        };
        if (Object.values(values).some(Number.isNaN)) {
          this.errorMsg = '用量和限额只能填写整数。';
          this.render();
          break;
        }
        await this.act({ action: 'configure', ...values }, () => {
          this.clearFields(USAGE_FIELDS);
          this.toast('已保存用量与限额设置');
        });
        break;
      }
      case 'pick-plan':
        this.form.set('u-limit', el.dataset.credits || '');
        this.render();
        break;
      case 'acknowledge-usage':
        await this.act({ action: 'acknowledge_usage' }, () => this.toast('已确认用量，可以继续'));
        break;
      case 'save-advanced': {
        if (!s) break;
        const timeout = this.numberField('s-timeout', s.commandTimeoutSecs ?? 120);
        if (Number.isNaN(timeout)) {
          this.errorMsg = '命令超时只能填写整数秒。';
          this.render();
          break;
        }
        await this.act({
          action: 'configure',
          commandTimeoutSecs: timeout,
          customInstructions: this.field('s-custom', s.customInstructions ?? ''),
        }, () => {
          this.clearFields(ADVANCED_FIELDS);
          this.toast('已保存高级设置');
        });
        break;
      }
      case 'discard-form':
        this.clearFields(el.dataset.group === 'usage' ? USAGE_FIELDS : ADVANCED_FIELDS);
        this.render();
        break;
      case 'reconnect':
        // Without a host there is nobody to pass the request on.
        if (this.bridge.isConnected()) await this.act({ action: 'reconnect' });
        else await this.start();
        break;
      case 'dismiss-error':
        this.dismissedWarning = this.problem() === s?.warning ? s.warning : this.dismissedWarning;
        this.errorMsg = '';
        this.linkError = '';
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
    const s = this.snap;
    const problem = this.problem();

    if (!s) {
      this.show(`
        <div class="lqc-main">
          <div class="lqc-welcome">
            ${__LQC_LOGO__}
            <h2>Light QwenCloud</h2>
            <p>${problem ? esc(problem) : '正在连接本机 Rust 引擎…'}</p>
            ${problem ? '<button type="button" class="lqc-btn primary" data-act="reconnect">重试连接</button>' : ''}
          </div>
        </div>`);
      return;
    }

    const dotClass = s.mode === 'Yolo' ? 'yolo' : s.busy ? 'busy' : s.configured ? 'ok' : '';
    const canAttach = this.bridge.canAttachContext();
    const canMsg = this.bridge.canMessage();
    const undoCount = s.undoCount ?? (s.undo ? 1 : 0);

    const railHtml = `
      <aside class="lqc-rail" data-key="rail">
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
      <aside class="lqc-inspector-inline" data-key="inspector">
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

    // Another tab or conversation is another page, with its own scroll position.
    const bodyKey = this.tab === 'chat' ? `chat-${s.conversationId}` : this.tab;
    const problemHtml = problem
      ? `<div class="lqc-banner error" data-key="problem"><span>${esc(problem)}</span>${problem === this.linkError ? '<button type="button" class="lqc-btn sm" data-act="reconnect">重试连接</button>' : ''}<button type="button" class="lqc-btn sm ghost" data-act="dismiss-error">×</button></div>`
      : '';

    this.show(`
      <div class="lqc-shell ${s.project ? 'has-inspector' : ''}" data-key="shell">
        ${railHtml}
        <main class="lqc-main" data-key="main">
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
            <button type="button" class="lqc-btn sm ghost" data-act="open-find" title="搜索当前对话 (${FIND_KEY})">查找</button>
            <button type="button" class="lqc-btn sm" data-act="new-chat" ${s.busy ? 'disabled' : ''}>新对话</button>
          </header>

          <nav class="lqc-tabs">
            ${(['chat', 'files', 'git', 'history', 'usage', 'settings'] as Tab[]).map((t) => {
              const label = { chat: '对话', files: '文件', git: 'Git', history: '历史', usage: '用量', settings: '设置' }[t];
              return `<button type="button" class="lqc-tab ${this.tab === t ? 'active' : ''}" data-tab="${t}">${label}</button>`;
            }).join('')}
          </nav>

          <div class="lqc-ws-bar" data-key="workspace">
            <span class="lqc-ws-path" title="${esc(s.project || '无绑定项目')}">${s.project ? `📁 ${esc(s.project)}` : '无项目 · 仅对话或点击选择'}</span>
            ${s.git?.branch ? `<span class="lqc-badge ${s.git.dirty ? 'warn' : 'good'}">⎇ ${esc(s.git.branch)}${s.git.dirty ? '*' : ''}</span>` : ''}
            ${s.projectInstructions && s.loadProjectInstructions ? `<span class="lqc-badge accent">${esc(s.projectInstructions.source)}</span>` : ''}
            <button type="button" class="lqc-btn sm" data-act="pick-folder" ${s.busy ? 'disabled' : ''}>切换</button>
            <button type="button" class="lqc-btn sm ghost" data-act="browse-dirs" ${s.busy ? 'disabled' : ''}>浏览</button>
          </div>

          ${this.modal ? '' : problemHtml}
          ${this.picking ? '<div class="lqc-banner info" data-key="picking"><span>请在系统窗口中选择文件夹。没有看到窗口时，可以改用目录浏览器。</span><button type="button" class="lqc-btn sm" data-act="browse-dirs">改用目录浏览器</button></div>' : ''}
          ${this.toastMsg ? `<div class="lqc-banner info" data-key="toast"><span>${esc(this.toastMsg)}</span></div>` : ''}
          ${s.draft ? `<div class="lqc-banner warn" data-key="staged"><span>收到 Antigravity 草稿：${esc(s.draft.slice(0, 100))}${s.draft.length > 100 ? '…' : ''}</span><button type="button" class="lqc-btn sm primary" data-act="use-staged-draft">填入输入框</button><button type="button" class="lqc-btn sm ghost" data-act="drop-staged-draft">放弃</button></div>` : ''}

          <div class="lqc-body" data-key="${esc(bodyKey)}">${bodyHtml}</div>

          ${this.tab === 'chat' ? this.renderComposer(s) : ''}
        </main>
        ${inspectorHtml}
      </div>
      ${this.renderModal(s, problemHtml)}
    `, bodyKey);

    const modal = this.modal?.kind ?? '';
    if (modal !== this.shownModal) {
      this.shownModal = modal;
      const first = this.root.querySelector<HTMLInputElement | HTMLTextAreaElement>('[data-focus]');
      first?.focus();
      first?.select();
    }
  }

  /** Bring the page to this state and leave everything else as the user has it. */
  private show(html: string, bodyKey = '') {
    const atEnd = (el: Element) => el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    const before = this.root.querySelector<HTMLElement>('.lqc-body');
    const beforeKey = before?.dataset.key ?? '';
    if (before && beforeKey.startsWith('chat-')) {
      this.chatView = { conversation: beforeKey, top: before.scrollTop, atEnd: atEnd(before) };
    }
    const following = Array.from(this.root.querySelectorAll('[data-follow]')).filter(atEnd);
    const active = document.activeElement as HTMLInputElement | null;
    const focusKey = active?.dataset?.input || active?.id || '';
    const selection = active && 'selectionStart' in active ? [active.selectionStart, active.selectionEnd] : null;

    const next = document.createElement('template');
    next.innerHTML = html;
    morphChildren(this.root, next.content);

    for (const el of following) el.scrollTop = el.scrollHeight;
    const body = this.root.querySelector<HTMLElement>('.lqc-body');
    if (body && bodyKey.startsWith('chat-')) {
      const view = this.chatView?.conversation === bodyKey ? this.chatView : null;
      if (this.jumpToEnd || !view || view.atEnd) {
        body.scrollTop = body.scrollHeight;
      } else if (body !== before) {
        body.scrollTop = view.top;
      }
      this.jumpToEnd = false;
    }
    // Rarely a field is rebuilt because the page around it changed shape.
    if (focusKey && active && !active.isConnected) {
      const id = CSS.escape(focusKey);
      const field = this.root.querySelector<HTMLInputElement>(`[data-input="${id}"], #${id}`);
      field?.focus();
      if (field && selection && selection[0] !== null) {
        try { field.setSelectionRange(selection[0], selection[1]); } catch { /* number fields have no selection */ }
      }
    }
  }

  /** Rendering Markdown is the expensive part, and old messages do not change. */
  private renderMessage(key: string, m: MessageItem, flags: string, build: (blocks: string[]) => string): string {
    const signature = JSON.stringify([flags, m.role, m.at, m.reply, m.text, m.detail, m.reasoning]);
    const known = this.messageHtml.get(key);
    if (known?.key === signature) return known.html;
    const blocks: string[] = [];
    const html = build(blocks);
    blocks.forEach((code, n) => this.codeBlocks.set(`${key}-${n}`, code));
    this.messageHtml.set(key, { key: signature, html });
    return html;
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
      const key = m.index === undefined ? `note-${i}` : `m-${m.index}`;
      const canRetry = m.role === 'notice' && !s.busy && i === s.messages.length - 1 && Boolean(s.lastPrompt);
      const flags = [canAttach, canMsg, Boolean(s.project), canRetry].join();
      parts.push(this.renderMessage(key, m, flags, (blocks) => {
        const open = `data-key="${key}" data-static`;
        const at = `data-idx="${m.index ?? -1}"`;
        if (m.role === 'user') {
          return `<div class="lqc-msg user" ${open}>
            <div class="lqc-bubble-user">${esc(m.text)}</div>
            <div class="lqc-msg-actions">
              ${m.reply ? '<span class="lqc-badge">回答提问</span>' : ''}
              <span class="lqc-muted">${fmtTime(m.at)}</span>
              ${m.index !== undefined ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-branch" ${at}>编辑分支</button>` : ''}
              <button type="button" class="lqc-btn sm ghost" data-act="msg-copy" ${at}>复制</button>
            </div>
          </div>`;
        }
        if (m.role === 'assistant') {
          const reasoningHtml = m.reasoning
            ? `<details class="lqc-reasoning"><summary>思考过程 · ${m.reasoning.length} 字</summary><pre data-follow>${esc(m.reasoning)}</pre></details>`
            : '';
          return `<div class="lqc-msg-asst" ${open}>
            <div class="lqc-msg-head"><strong>QwenCloud</strong><span>${fmtTime(m.at)}</span></div>
            ${reasoningHtml}
            <div class="lqc-msg-text">${renderMarkdown(m.text, Boolean(s.project), blocks, `${key}-`)}</div>
            <div class="lqc-msg-actions">
              ${canAttach ? `<button type="button" class="lqc-btn sm quiet" data-act="msg-attach-agy" ${at}>附加到 Antigravity</button>` : ''}
              ${canMsg ? `<button type="button" class="lqc-btn sm" data-act="msg-send-agy" ${at}>发到对话</button>` : ''}
              ${canMsg ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-new-agy" ${at}>新会话</button>` : ''}
              <button type="button" class="lqc-btn sm ghost" data-act="msg-quote" ${at}>引用</button>
              ${m.index !== undefined ? `<button type="button" class="lqc-btn sm ghost" data-act="msg-branch" ${at}>分支</button>` : ''}
              <button type="button" class="lqc-btn sm ghost" data-act="msg-copy" ${at}>复制</button>
            </div>
          </div>`;
        }
        if (m.role === 'tool') {
          const isBad = m.text.startsWith('已拒绝') || m.text.startsWith('未完成') || m.text.startsWith('已阻止');
          return `<details class="lqc-tool-card ${isBad ? 'bad' : ''}" ${open}>
            <summary><span>${esc(m.text)}</span><span class="lqc-muted">${m.detail ? '展开' : '无输出'}</span></summary>
            ${m.detail ? `<pre>${esc(m.detail)}</pre>` : ''}
          </details>`;
        }
        const neutral = m.text.includes('已停止') || m.text.includes('中止');
        return `<div class="lqc-notice ${neutral ? 'neutral' : ''}" ${open}>
          <span>${esc(m.text)}</span>
          ${canRetry ? '<button type="button" class="lqc-btn sm" data-act="retry-last" title="重新发送上一条问题，不影响输入框中的草稿">重试上条</button>' : ''}
        </div>`;
      }));
    });

    if (s.approval) {
      const a = s.approval;
      const isDiff = ['replace_text', 'multi_replace_text', 'undo_edit'].includes(a.tool);
      parts.push(`<div class="lqc-card ${a.can_run ? 'danger' : ''}" data-key="approval-${esc(a.id)}">
        <div class="lqc-between"><strong>${esc(a.label)}</strong><span class="lqc-badge warn">${a.question ? '等待回答' : '等待确认'}</span></div>
        ${isDiff ? `<div class="lqc-diff-box">${renderDiffLines(a.preview)}</div>` : `<pre style="margin:0;white-space:pre-wrap;font-family:var(--mono);font-size:11.5px;max-height:200px;overflow:auto;background:var(--bg-2);padding:8px;border-radius:7px">${esc(a.preview)}</pre>`}
        ${a.question
          ? textarea('class="lqc-input" data-input="approvalAnswer" rows="2" placeholder="输入你的回答…"', this.approvalAnswer)
          : `<input class="lqc-input" data-input="rejectReason" maxlength="2000" placeholder="拒绝时可以说明原因，会一并告诉模型" value="${esc(this.rejectReason)}">`}
        ${a.can_run ? '<div class="lqc-muted" style="color:var(--bad)">命令以当前用户权限运行，可访问项目外文件和网络。</div>' : ''}
        <div class="lqc-between">
          <button type="button" class="lqc-btn sm ghost" data-act="stop">停止本轮</button>
          <div class="lqc-row">
            <button type="button" class="lqc-btn sm" data-act="reject" data-id="${esc(a.id)}">拒绝</button>
            <button type="button" class="lqc-btn sm primary" data-act="approve" data-id="${esc(a.id)}">${a.question ? '提交回答' : '仅允许这次'}</button>
          </div>
        </div>
      </div>`);
    }

    if (s.busy && (!s.messages.length || s.messages[s.messages.length - 1].role !== 'assistant')) {
      parts.push(`<div class="lqc-muted" data-key="progress">● ${esc(s.status)}…</div>`);
    }
    parts.push('</div>');
    return parts.join('');
  }

  private renderComposer(s: Snapshot): string {
    const isFav = s.favorites.includes(s.model);
    const filter = this.modelFilter.trim().toLowerCase();
    // The model in use is always listed. Without it the browser would show
    // the first match, although messages go to another model.
    const known = s.models.includes(s.model) ? s.models : [s.model, ...s.models];
    const matchModels = known.filter((m) => m === s.model || !filter || m.toLowerCase().includes(filter));
    const favs = matchModels.filter((m) => s.favorites.includes(m));
    const qwen = matchModels.filter((m) => m.startsWith('qwen') && !s.favorites.includes(m));
    const glm = matchModels.filter((m) => m.startsWith('glm') && !s.favorites.includes(m));
    const ds = matchModels.filter((m) => m.startsWith('deepseek') && !s.favorites.includes(m));
    const others = matchModels.filter((m) => m !== 'auto' && ![favs, qwen, glm, ds].some((list) => list.includes(m)));
    const optGroup = (label: string, list: string[]) =>
      list.length ? `<optgroup label="${label}">${list.map((m) => `<option value="${esc(m)}" ${s.model === m ? 'selected' : ''}>${esc(m)}</option>`).join('')}</optgroup>` : '';

    const modeCls = s.mode === 'Yolo' ? 'yolo' : s.mode === 'AutoRead' ? 'autoread' : '';
    const est = s.context.estTokens ?? Math.floor(s.context.bytes / 3);

    return `<div class="lqc-composer-wrap" data-key="composer">
      <div class="lqc-composer">
        ${textarea(`data-input="draft" placeholder="${s.busy ? '可先起草下一条消息…' : '输入任务，Enter 发送，Shift+Enter 换行…'}"`, this.draftText)}
        <div class="lqc-composer-bar">
          <select class="lqc-select" data-bind="model" ${s.busy ? 'disabled' : ''} title="选择模型">
            ${matchModels.includes('auto') ? `<option value="auto" ${s.model === 'auto' ? 'selected' : ''}>Auto（平台路由）</option>` : ''}
            ${optGroup('已收藏', favs)}
            ${optGroup('Qwen', qwen)}
            ${optGroup('GLM', glm)}
            ${optGroup('DeepSeek', ds)}
            ${optGroup('其他', others)}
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
          <button type="button" class="lqc-send-btn ${s.busy ? 'stop' : ''}" data-once data-act="${s.busy ? 'stop' : 'send'}" title="${s.busy ? '停止' : '发送'}">${s.busy ? '■' : '↑'}</button>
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
      <div class="lqc-list-item ${h.id === s.conversationId ? 'active' : ''}" data-key="${esc(h.id)}">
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
      ${preview ? `<div class="lqc-card" data-key="preview-${esc(preview.path)}">
        <div class="lqc-between">
          <strong style="font-family:var(--mono);font-size:12px">${esc(preview.path)}（共 ${preview.totalLines} 行）</strong>
          <button type="button" class="lqc-btn sm ghost" data-open-file="${esc(preview.path)}">在 Antigravity 打开 ↗</button>
        </div>
        <div class="lqc-row">
          <label class="lqc-muted">起始行 <input id="exc-first" data-form class="lqc-input" type="number" min="1" max="${preview.totalLines}" value="${esc(this.field('exc-first', preview.first))}" style="width:74px"></label>
          <label class="lqc-muted">结束行 <input id="exc-last" data-form class="lqc-input" type="number" min="1" max="${preview.totalLines}" value="${esc(this.field('exc-last', preview.last))}" style="width:74px"></label>
          <button type="button" class="lqc-btn sm primary" data-act="excerpt-add">加入草稿</button>
        </div>
        <div class="lqc-file-preview">${preview.content.split('\n').map((line, i) => `<div class="lqc-file-line"><b>${preview.first + i}</b><span>${esc(line)}</span></div>`).join('')}</div>
      </div>` : ''}
      <div data-key="files" style="display:flex;flex-direction:column;gap:2px">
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
          <strong>${g ? `分支 ${esc(g.branch || 'HEAD')}` : this.gitData.error ? '无法读取 Git 仓库' : '未检测到 Git 仓库'}</strong>
          ${g ? `<span class="lqc-muted" style="margin-left:8px">暂存 ${g.staged} · 未暂存 ${g.unstaged} · 未跟踪 ${g.untracked}</span>` : ''}
        </div>
        <div class="lqc-row">
          <label class="lqc-muted"><input type="checkbox" data-bind="gitStaged" ${this.gitData.staged ? 'checked' : ''}> 已暂存</label>
          <button type="button" class="lqc-btn sm" data-act="refresh-git">刷新</button>
        </div>
      </div>
      ${g?.changedFiles?.length ? `<div class="lqc-row">${g.changedFiles.map((f) => `<button type="button" class="lqc-btn sm ${this.gitData.selectedFile === f ? 'primary' : ''}" data-act="git-file" data-path="${esc(f)}">${esc(f)}</button>`).join('')}</div>` : ''}
      ${this.gitData.error ? `<div class="lqc-notice" data-key="git-error"><span>${esc(this.gitData.error)}</span></div>` : ''}
      ${this.gitData.diff
        ? `<div class="lqc-diff-box tall" data-key="diff-${esc(this.gitData.selectedFile)}">${renderGitDiff(this.gitData.diff)}</div>`
        : g && !this.gitData.error
          ? `<div class="lqc-muted" data-key="no-diff">${this.gitData.staged ? '没有已暂存的差异。' : '没有未暂存的差异。已暂存的内容请勾选「已暂存」，未跟踪的新文件没有差异可显示。'}</div>`
          : ''}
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
      ${s.usage.unreported > 0 ? `<div class="lqc-notice" data-key="unreported"><span>${fmtNum(s.usage.unreported)} 次请求缺少完整用量，实际消耗可能更高。设有会话阈值时，核对后才能继续。</span><button type="button" class="lqc-btn sm" data-act="acknowledge-usage" ${s.busy ? 'disabled' : ''}>核对用量并继续</button></div>` : ''}
      ${s.turnReport ? `<div class="lqc-card" data-key="report"><strong>上一轮统计</strong><div style="white-space:pre-line;font-size:12px;color:var(--ink-2)">${esc(s.turnReport)}</div></div>` : ''}
      <div class="lqc-card" data-key="credits">
        <div class="lqc-between"><strong>个人套餐 Credits（手动记录）</strong><button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${PLAN_PAGE}">官网用量页 ↗</button></div>
        <div class="lqc-progress"><i class="${pct >= 90 ? 'high' : ''}" style="width:${pct}%"></i></div>
        <div class="lqc-row">
          <label class="lqc-muted" style="flex:1">已用 <input id="u-used" data-form class="lqc-input" inputmode="numeric" value="${esc(this.field('u-used', used ?? ''))}" placeholder="未记录"></label>
          <label class="lqc-muted" style="flex:1">总额度 <input id="u-limit" data-form class="lqc-input" type="number" value="${esc(this.field('u-limit', limit))}"></label>
        </div>
        ${s.plans?.length ? `<div class="lqc-row"><span class="lqc-muted">套餐档位</span>${s.plans.map(([name, credits]) => `<button type="button" class="lqc-btn sm ${Number(this.field('u-limit', limit)) === credits ? 'primary' : ''}" data-act="pick-plan" data-credits="${credits}" title="每月 ${fmtNum(credits)} Credits">${esc(name)}</button>`).join('')}</div>` : ''}
        <div class="lqc-row">
          <label class="lqc-muted" style="flex:1">每轮请求上限 <input id="u-rounds" data-form class="lqc-input" type="number" min="1" max="32" value="${esc(this.field('u-rounds', s.maxRounds ?? 12))}"></label>
          <label class="lqc-muted" style="flex:1">单次输出上限 <input id="u-output" data-form class="lqc-input" type="number" min="256" max="${s.maxOutputLimit ?? 65536}" value="${esc(this.field('u-output', s.maxOutput ?? 8192))}"></label>
          <label class="lqc-muted" style="flex:1">会话暂停阈值 <input id="u-stop" data-form class="lqc-input" type="number" min="0" value="${esc(this.field('u-stop', s.tokenStop ?? 0))}"></label>
        </div>
        <div class="lqc-between">
          <button type="button" class="lqc-btn primary" data-act="save-usage">保存用量与限额设置</button>
          ${this.unsavedNote(USAGE_FIELDS, 'usage')}
        </div>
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
        <label class="lqc-muted" title="仅在服务拒绝开始处理时重发（限流、繁忙或无法连接）。回复中断后不会重发。"><input type="checkbox" data-bind="autoRetry" ${s.autoRetry !== false ? 'checked' : ''}> 繁忙时自动重试，最多 3 次（回复中断后不会重发）</label>
        <label class="lqc-muted">命令超时（30–600 秒）<input id="s-timeout" data-form class="lqc-input" type="number" min="30" max="600" value="${esc(this.field('s-timeout', s.commandTimeoutSecs ?? 120))}" style="width:120px;margin-left:8px"></label>
        <label class="lqc-muted">自定义指令（最多 8 KiB）</label>
        ${textarea('id="s-custom" data-form class="lqc-input" rows="3" placeholder="例如：优先使用简洁中文回复，改动后列出验证步骤。"', this.field('s-custom', s.customInstructions ?? ''))}
        <div class="lqc-between">
          <button type="button" class="lqc-btn sm ghost" data-act="open-url" data-url="${PLAN_DOC}">官方说明 ↗</button>
          <div class="lqc-row">
            ${this.unsavedNote(ADVANCED_FIELDS, 'advanced')}
            <button type="button" class="lqc-btn primary" data-act="save-advanced">保存高级设置</button>
          </div>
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

  private renderModal(s: Snapshot, problemHtml: string): string {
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
        <div class="lqc-muted">只撤销这一次内置修改，新建的文件会被删除。文件若已变化，操作会停止。</div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn danger" data-act="confirm-undo" data-id="${esc(s.undo.id)}">确认撤销</button></div>`;
    } else if (m.kind === 'branch') {
      content = `<h3>从此处创建分支</h3>
        <div class="lqc-card"><div class="lqc-muted">${esc(m.role)}</div><div>${esc(m.preview)}</div></div>
        <div class="lqc-muted">原对话保持不变。新分支清空 YOLO、正文共享和工具记录。</div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn primary" data-act="confirm-branch" data-index="${m.index}">创建分支</button></div>`;
    } else if (m.kind === 'dir') {
      content = `<h3>选择本机项目文件夹</h3>
        <div class="lqc-row">
          <input id="dir-path" data-form data-focus class="lqc-input" style="flex:1;min-width:180px;width:auto;font-family:var(--mono)" placeholder="输入或粘贴文件夹路径，按 Enter 前往" value="${esc(this.field('dir-path', m.current))}">
          <button type="button" class="lqc-btn" data-act="go-dir">前往</button>
        </div>
        <div class="lqc-row">
          ${m.parent ? `<button type="button" class="lqc-btn sm" data-act="browse-dirs" data-path="${esc(m.parent)}">↑ ${m.parent === '::drives' ? '所有磁盘' : '上级目录'}</button>` : ''}
          ${m.selectable ? `<button type="button" class="lqc-btn sm primary" data-act="choose-dir" data-path="${esc(m.current)}">选择「${esc(baseName(m.current))}」</button>` : '<span class="lqc-muted">请选择其中的文件夹</span>'}
        </div>
        <div data-key="list-${esc(m.current)}" style="max-height:260px;overflow-y:auto;display:flex;flex-direction:column;gap:3px">
          ${m.entries.map((e) => `<button type="button" class="lqc-btn" style="flex:none;justify-content:flex-start" data-act="browse-dirs" data-once data-path="${esc(e.path)}">📁 ${esc(e.name)}</button>`).join('') || '<div class="lqc-muted">无子文件夹</div>'}
          ${m.more ? '<div class="lqc-muted">文件夹较多，只列出前面一部分。可以在上方输入完整路径。</div>' : ''}
        </div>
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">关闭</button><button type="button" class="lqc-btn sm ghost" data-act="pick-folder">用系统窗口选择</button></div>`;
    } else if (m.kind === 'rename') {
      content = `<h3>重命名会话</h3>
        <input id="rename-val" data-form data-focus class="lqc-input" maxlength="80" value="${esc(this.field('rename-val', m.title))}">
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">取消</button><button type="button" class="lqc-btn primary" data-act="confirm-rename" data-id="${esc(m.id)}" data-title="${esc(m.title)}">保存</button></div>`;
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
        <input class="lqc-input" data-input="findQuery" data-focus placeholder="输入关键词…" value="${esc(this.findQuery)}">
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
          <input id="tpl-name" data-form class="lqc-input" placeholder="模板名称（如：安全审查）" value="${esc(this.field('tpl-name', ''))}">
          ${textarea('id="tpl-text" data-form class="lqc-input" rows="2" placeholder="模板正文…"', this.field('tpl-text', ''))}
          <button type="button" class="lqc-btn sm primary" data-act="add-template">新增模板</button>
        </div>
        <button type="button" class="lqc-btn" data-act="close-modal">关闭</button>`;
    } else if (m.kind === 'copy') {
      content = `<h3>请手动复制</h3>
        <div class="lqc-muted">当前环境不允许直接写入剪贴板。下面的内容已经选中，可以用快捷键复制。</div>
        ${textarea('class="lqc-input lqc-copy-box" data-key="copy-box" data-focus readonly rows="12"', m.text)}
        <div class="lqc-between"><button type="button" class="lqc-btn" data-act="close-modal">关闭</button></div>`;
    }
    return `<div class="lqc-modal-backdrop" data-act="close-modal" data-key="modal-${m.kind}">
      <div class="lqc-modal">${problemHtml}${content}</div>
    </div>`;
  }
}

const el = document.getElementById('app');
if (el) new QwenApp(el);
