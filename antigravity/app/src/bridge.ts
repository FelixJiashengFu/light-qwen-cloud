import {
  App,
  McpUiOpenLinkResultSchema,
  applyDocumentTheme,
  applyHostStyleVariables,
} from '@modelcontextprotocol/ext-apps';

declare const __LQC_VERSION__: string;

/** Issued by the local server with this page. It rejects panel calls without it. */
const PANEL_TOKEN = document.documentElement.dataset.panelToken ?? '';

export type RpcReply = {
  ok: boolean;
  unchanged?: boolean;
  error?: string;
  editorText?: string;
  snapshot?: Snapshot;
  [k: string]: unknown;
};

export type ThinkingOption = {
  value: string;
  label: string;
  description: string;
};

export type MessageItem = {
  index?: number;
  role: 'user' | 'assistant' | 'tool' | 'notice';
  text: string;
  detail?: string;
  reasoning?: string;
  /** The user's answer to a question asked during a turn. */
  reply?: boolean;
  at: number;
};

export type SummaryItem = {
  id: string;
  title: string;
  updated: number;
  pinned: boolean;
  model: string;
  messages: number;
  total: number;
  snippet: string;
};

export type ApprovalItem = {
  id: string;
  tool: string;
  label: string;
  preview: string;
  question: boolean;
  can_run: boolean;
};

export type GitInfo = {
  branch: string;
  dirty: boolean;
  staged: number;
  unstaged: number;
  untracked: number;
  changedFiles: string[];
};

export type PromptTemplate = {
  id: string;
  name: string;
  text: string;
};

export type Snapshot = {
  version: string;
  revision: number;
  project: string;
  projects: string[];
  sessionId: string;
  configured: boolean;
  source: string;
  canPersistKey: boolean;
  models: string[];
  model: string;
  mode: 'Chat' | 'Read' | 'AutoRead' | 'Review' | 'Yolo';
  thinking: string;
  thinkingByModel?: Record<string, string>;
  share: boolean;
  scope: 'All' | 'Recent12' | 'Recent8' | 'Recent4' | 'Current';
  context: {
    start: number;
    included: number;
    available: number;
    bytes: number;
    estTokens?: number;
  };
  favorites: string[];
  branchOf: string | null;
  turnReport: string | null;
  thinkingOptions: ThinkingOption[];
  thinkingHint: string;
  busy: boolean;
  status: string;
  warning: string | null;
  conversationId: string;
  title: string;
  messages: MessageItem[];
  usage: {
    input: number;
    output: number;
    cached?: number;
    requests: number;
    unreported: number;
  };
  history: SummaryItem[];
  draft: string;
  draftId: string;
  savedDraft?: string;
  openSeq: number;
  openSessionId: string;
  approval: ApprovalItem | null;
  undo: ApprovalItem | null;
  undoCount?: number;
  commandTimeoutSecs?: number;
  autoRetry?: boolean;
  maxRounds?: number;
  maxOutput?: number;
  maxOutputLimit?: number;
  tokenStop?: number;
  loadProjectInstructions?: boolean;
  customInstructions?: string;
  creditUsed?: number | null;
  creditLimit?: number;
  /** Name and monthly Credits of each plan. */
  plans?: [string, number][];
  creditUpdated?: number;
  templates?: PromptTemplate[];
  projectInstructions?: { source: string; bytes: number } | null;
  git?: GitInfo | null;
  lastPrompt?: string | null;
};

export type ToolPayload = {
  tab?: string;
  workspace?: string;
  hasDraft?: boolean;
  error?: string;
};

function toFileUri(absPath: string): string {
  const normalized = absPath.replace(/\\/g, '/');
  if (/^[A-Za-z]:\//.test(normalized)) {
    return 'file:///' + normalized.split('/').map(encodeURIComponent).join('/').replace('%3A', ':');
  }
  return 'file://' + normalized.split('/').map(encodeURIComponent).join('/');
}

export class HostBridge {
  private app: App;
  private connected = false;
  private mutationQueue: Promise<unknown> = Promise.resolve();
  private onToolPayload?: (payload: ToolPayload) => void;
  private onThemeChanged?: (theme: 'light' | 'dark') => void;

  constructor(opts: {
    onToolPayload?: (payload: ToolPayload) => void;
    onThemeChanged?: (theme: 'light' | 'dark') => void;
  }) {
    this.onToolPayload = opts.onToolPayload;
    this.onThemeChanged = opts.onThemeChanged;
    this.app = new App({ name: 'light-qwen-cloud', version: __LQC_VERSION__ }, {});

    // Always register handlers before connect().
    this.app.onhostcontextchanged = (ctx) => {
      if (ctx.theme) {
        applyDocumentTheme(ctx.theme);
        this.onThemeChanged?.(ctx.theme);
      }
      if (ctx.styles?.variables) applyHostStyleVariables(ctx.styles.variables);
    };

    this.app.ontoolresult = (result) => {
      const sc = result?.structuredContent as ToolPayload | undefined;
      if (sc && typeof sc === 'object') {
        this.onToolPayload?.(sc);
      }
    };
  }

  async connect(): Promise<void> {
    await this.app.connect();
    this.connected = true;
    const ctx = this.app.getHostContext();
    if (ctx?.theme) {
      applyDocumentTheme(ctx.theme);
      this.onThemeChanged?.(ctx.theme);
    }
    if (ctx?.styles?.variables) applyHostStyleVariables(ctx.styles.variables);
  }

  isConnected(): boolean {
    return this.connected;
  }

  getCaps() {
    return this.connected ? (this.app.getHostCapabilities() ?? {}) : {};
  }

  canMessage(): boolean {
    return Boolean(this.getCaps().message);
  }

  canAttachContext(): boolean {
    return Boolean(this.getCaps().updateModelContext);
  }

  canOpenLinks(): boolean {
    return Boolean(this.getCaps().openLinks);
  }

  async poll(payload: Record<string, unknown>): Promise<RpcReply> {
    const res = await this.app.callServerTool({
      name: 'qwen_panel_rpc',
      arguments: { ...payload, panelToken: PANEL_TOKEN },
    });
    const sc = res.structuredContent as RpcReply | undefined;
    if (sc && typeof sc === 'object') return sc;
    return { ok: false, error: res.isError ? '主机未能连接 Qwen 服务。' : '响应格式无效。' };
  }

  mutate(payload: Record<string, unknown>): Promise<RpcReply> {
    const run = async (): Promise<RpcReply> => {
      try {
        return await this.poll(payload);
      } catch (e) {
        return { ok: false, error: e instanceof Error ? e.message : String(e) };
      }
    };
    const next = this.mutationQueue.then(run, run);
    this.mutationQueue = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }

  async openFileInAntigravity(absPath: string): Promise<boolean> {
    if (!this.connected) return false;
    try {
      const result = (await this.app.request(
        {
          method: 'com.google.antigravity/toggle-aux-pane',
          params: { tabType: 'fileView', uri: toFileUri(absPath) },
        },
        McpUiOpenLinkResultSchema,
      )) as { isError?: boolean } | undefined;
      return !result?.isError;
    } catch {
      return false;
    }
  }

  async attachContext(label: string, description: string, text: string): Promise<boolean> {
    if (!this.canAttachContext()) return false;
    await this.app.updateModelContext({
      content: [
        {
          type: 'text',
          text,
          _meta: {
            'com.google.antigravity/ui': { label, description },
          },
        } as never,
      ],
    });
    return true;
  }

  async sendMessage(text: string, newChat = false): Promise<boolean> {
    if (!this.canMessage()) return false;
    await this.app.sendMessage(
      { role: 'user', content: [{ type: 'text', text }] },
      newChat ? ({ _meta: { 'com.google.antigravity/message': { target: 'new' } } } as never) : undefined,
    );
    return true;
  }

  async openLink(url: string): Promise<void> {
    if (this.canOpenLinks()) {
      await this.app.openLink({ url });
    } else {
      window.open(url, '_blank', 'noopener,noreferrer');
    }
  }
}
