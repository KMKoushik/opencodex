import { z } from 'zod';
import {
  apiErrorSchema,
  type Automation,
  type AutomationChange,
  type AutomationRow,
  type AutomationRun,
  type AutomationSummary,
  connectionSchema,
  projectSchema,
  folderListSchema,
  sessionPageSchema,
  type OpenCodeProject,
  type ProjectUpdate,
  type SessionInfo,
  type SessionListOutput,
  type SessionMessagesResponse,
  type SessionInboxInfo,
  type SessionInboxUser,
  type SessionActive,
  type PermissionRequest,
  type PermissionReply,
  type FormInfo,
  type CommandInfo,
  sessionActionSchema,
  sessionUnreadSchema,
  sessionAccessSchema,
  type SessionAttention,
  type SessionFocusAction,
  type FormAnswer,
  type ModelCatalog,
  type ModelRef,
  type PromptFiles,
  type PromptMention,
  type MessageAnnotations,
  type WorkspaceVcs,
  type WorkspaceSkills,
  type McpServer,
  type McpSignIn,
  type McpSignInStatus,
  type WorkspaceFile,
  type FileSystemEntry,
  type FileDiffInfo,
  type Pty,
  type ShellInfo,
  type ShellOutputOutput,
  type SideChatPluginStatus,
  type UsageLimits,
  type UsagePeriod,
  type UsageStats,
  type WorktreeDirectory,
  type Task,
  type TaskCreate,
  type TaskUpdate,
  type TasksPluginStatus,
} from '@opencodex/contracts';
import type {
  AppInfo,
  AppModel,
  AppRun,
  CanvasData,
  CanvasFiles,
  CanvasIcon,
  CanvasInfo,
  CanvasSource,
} from '@opencodex/contracts/canvas';
import type { RemoteConfig, RemotePairCode, RemoteStatus } from '@opencodex/contracts/remote';
import { requirePairing } from './remote';

export class GatewayRequestError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

async function nativeRequest<T>(path: string, options?: RequestInit): Promise<T> {
  const response = await fetch(`/api${path}`, {
    ...options,
    headers: { 'Content-Type': 'application/json', ...options?.headers },
    signal: options?.signal ?? AbortSignal.timeout(30_000),
  });
  if (response.status === 401) requirePairing();
  const body = await response.json();
  if (!response.ok) {
    const error = apiErrorSchema.safeParse(body);
    throw new GatewayRequestError(
      error.success ? error.data.message : 'The gateway could not complete this request.',
      response.status,
    );
  }
  return body;
}

async function request<T>(path: string, schema: z.ZodType<T>, options?: RequestInit): Promise<T> {
  return schema.parse(await nativeRequest(path, options));
}

const sessionPath = (id: string) => `/sessions/${encodeURIComponent(id)}`;
const canvasPath = (id: string) => `/canvases/${encodeURIComponent(id)}`;
const signInPath = (attempt: McpSignIn) =>
  `/mcp/sign-in/${encodeURIComponent(attempt.integrationID)}/${encodeURIComponent(attempt.attemptID)}`;

/** A compare-and-swap write; a conflict returns the current value instead of failing. */
async function writeCanvasValue(
  id: string,
  key: string,
  value: unknown,
  rev: string | null,
): Promise<{ ok: true; rev: string } | { ok: false; value: unknown; rev: string | null }> {
  const response = await fetch(`/api${canvasPath(id)}/data/${encodeURIComponent(key)}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ value, rev }),
    signal: AbortSignal.timeout(30_000),
  });
  const body = await response.json().catch(() => null);
  if (response.status === 409) return { ok: false, value: body.value, rev: body.rev };
  if (!response.ok) {
    const error = apiErrorSchema.safeParse(body);
    throw new Error(error.success ? error.data.message : 'The canvas value couldn’t be saved.');
  }
  return { ok: true, rev: body.rev };
}

const post = (body?: unknown): RequestInit => ({ method: 'POST', body: JSON.stringify(body) });

export const api = {
  mediaURL: (directory: string, path: string) =>
    `/api/workspace/media?${new URLSearchParams({ directory, path })}`,
  fileLocation: (directory: string, path: string) =>
    nativeRequest<{ path: string }>(
      `/workspace/file-location?${new URLSearchParams({ directory, path })}`,
    ),
  shells: (directory: string, signal: AbortSignal) =>
    nativeRequest<ShellInfo[]>(`/shells?${new URLSearchParams({ directory })}`, { signal }),
  shell: (directory: string, id: string, signal: AbortSignal) =>
    nativeRequest<ShellInfo>(
      `/shells/${encodeURIComponent(id)}?${new URLSearchParams({ directory })}`,
      { signal },
    ),
  shellOutput: (directory: string, id: string, cursor: number | undefined, signal: AbortSignal) =>
    nativeRequest<ShellOutputOutput['data']>(
      `/shells/${encodeURIComponent(id)}/output?${new URLSearchParams({ directory, ...(cursor === undefined ? {} : { cursor: String(cursor) }) })}`,
      { signal },
    ),
  stopShell: (directory: string, id: string) =>
    nativeRequest<{ ok: true }>(
      `/shells/${encodeURIComponent(id)}?${new URLSearchParams({ directory })}`,
      { method: 'DELETE' },
    ),
  terminals: (directory: string, signal: AbortSignal) =>
    nativeRequest<Pty[]>(`/terminals?${new URLSearchParams({ directory })}`, { signal }),
  createTerminal: (directory: string) =>
    nativeRequest<Pty>(`/terminals?${new URLSearchParams({ directory })}`, post()),
  removeTerminal: (directory: string, id: string) =>
    nativeRequest<{ ok: true }>(
      `/terminals/${encodeURIComponent(id)}?${new URLSearchParams({ directory })}`,
      { method: 'DELETE' },
    ),
  resizeTerminal: (
    directory: string,
    id: string,
    size: { cols: number; rows: number },
    signal: AbortSignal,
  ) =>
    nativeRequest<Pty>(
      `/terminals/${encodeURIComponent(id)}?${new URLSearchParams({ directory })}`,
      { method: 'PATCH', body: JSON.stringify({ size }), signal },
    ),
  commands: (directory: string, signal: AbortSignal) =>
    nativeRequest<CommandInfo[]>(`/commands?${new URLSearchParams({ directory })}`, { signal }),
  sessionAction: (id: string, input: z.infer<typeof sessionActionSchema>) =>
    nativeRequest<SessionInfo | null>(`${sessionPath(id)}/action`, {
      ...post(input),
      // The gateway waits up to 90 seconds for OpenCode's title model.
      ...(input.action === 'regenerate-title' ? { signal: AbortSignal.timeout(95_000) } : {}),
    }),
  exportSession: async (id: string, format: 'markdown' | 'json') => {
    const response = await fetch(
      `/api${sessionPath(id)}/export?${new URLSearchParams({ format })}`,
      {
        signal: AbortSignal.timeout(60_000),
      },
    );
    if (response.status === 401) requirePairing();
    if (!response.ok) {
      const error = apiErrorSchema.safeParse(await response.json().catch(() => null));
      throw new Error(
        error.success ? error.data.message : 'The gateway could not export this thread.',
      );
    }
    return response.blob();
  },
  files: (directory: string, path: string, query: string, signal: AbortSignal) =>
    nativeRequest<FileSystemEntry[]>(
      `/workspace/files?${new URLSearchParams({ directory, ...(path ? { path } : {}), ...(query ? { query } : {}) })}`,
      { signal },
    ),
  file: (directory: string, path: string, signal: AbortSignal) =>
    nativeRequest<WorkspaceFile>(`/workspace/file?${new URLSearchParams({ directory, path })}`, {
      signal,
    }),
  saveFile: (input: { directory: string; path: string; text: string; version: string }) =>
    nativeRequest<WorkspaceFile>('/workspace/file', { method: 'PUT', body: JSON.stringify(input) }),
  changes: (directory: string, mode: 'working' | 'branch', signal: AbortSignal) =>
    nativeRequest<WorkspaceVcs['files']>(
      `/workspace/diff?${new URLSearchParams({ directory, mode })}`,
      { signal },
    ),
  diff: (directory: string, mode: 'working' | 'branch', path: string, signal: AbortSignal) =>
    nativeRequest<FileDiffInfo | null>(
      `/workspace/diff?${new URLSearchParams({ directory, mode, path })}`,
      { signal },
    ),
  fullDiff: (directory: string, mode: 'working' | 'branch', path: string) =>
    nativeRequest<FileDiffInfo | null>(
      `/workspace/diff?${new URLSearchParams({ directory, mode, path, full: '1' })}`,
    ),
  workspaceVcs: (directory: string, signal: AbortSignal) =>
    nativeRequest<WorkspaceVcs>(`/workspace/vcs?${new URLSearchParams({ directory })}`, { signal }),
  branches: (directory: string, search: string, signal: AbortSignal) =>
    nativeRequest<string[]>(`/workspace/branches?${new URLSearchParams({ directory, search })}`, {
      signal,
    }),
  workspaceMcp: (directory: string, signal: AbortSignal) =>
    nativeRequest<McpServer[]>(`/workspace/mcp?${new URLSearchParams({ directory })}`, { signal }),
  mcpSignIn: (directory: string, server: string) =>
    nativeRequest<McpSignIn>('/mcp/sign-in', post({ directory, server })),
  mcpSignInStatus: (directory: string, attempt: McpSignIn, signal: AbortSignal) =>
    nativeRequest<McpSignInStatus>(`${signInPath(attempt)}?${new URLSearchParams({ directory })}`, {
      signal,
    }),
  mcpSignInComplete: (directory: string, attempt: McpSignIn, code: string) =>
    nativeRequest(`${signInPath(attempt)}/complete`, post({ directory, code })),
  mcpSignInCancel: (directory: string, attempt: McpSignIn) =>
    nativeRequest(`${signInPath(attempt)}?${new URLSearchParams({ directory })}`, {
      method: 'DELETE',
    }),
  workspaceSkills: (directory: string, signal: AbortSignal) =>
    nativeRequest<WorkspaceSkills>(`/workspace/skills?${new URLSearchParams({ directory })}`, {
      signal,
    }),
  models: (directory: string, signal: AbortSignal) =>
    nativeRequest<ModelCatalog>(`/models?${new URLSearchParams({ directory })}`, { signal }),
  selectModel: (id: string, model: ModelRef) =>
    nativeRequest(`${sessionPath(id)}/model`, post({ model })),
  projects: (signal: AbortSignal) => nativeRequest<OpenCodeProject[]>('/projects', { signal }),
  addProject: (directory: string) =>
    nativeRequest<OpenCodeProject>('/projects', post({ directory })),
  updateProject: (id: string, input: ProjectUpdate) =>
    nativeRequest<OpenCodeProject>(`/projects/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(input),
    }),
  projectInstructions: (id: string, signal: AbortSignal) =>
    nativeRequest<{ text: string }>(`/projects/${encodeURIComponent(id)}/instructions`, {
      signal,
    }),
  saveProjectInstructions: (id: string, text: string) =>
    nativeRequest<{ text: string }>(`/projects/${encodeURIComponent(id)}/instructions`, {
      method: 'PUT',
      body: JSON.stringify({ text }),
    }),
  /** OpenCode's global AGENTS.md, sent with every chat. */
  globalInstructions: (signal: AbortSignal) =>
    nativeRequest<{ text: string; path: string }>('/instructions', { signal }),
  saveGlobalInstructions: (text: string) =>
    nativeRequest<{ text: string; path: string }>('/instructions', {
      method: 'PUT',
      body: JSON.stringify({ text }),
    }),
  createSession: (directory: string, model?: ModelRef) =>
    nativeRequest<SessionInfo>('/sessions', post({ directory, model })),
  worktrees: (projectID: string, signal: AbortSignal) =>
    nativeRequest<WorktreeDirectory[]>(`/projects/${encodeURIComponent(projectID)}/worktrees`, {
      signal,
    }),
  removeWorktree: (projectID: string, directory: string) =>
    nativeRequest<{ ok: true }>(
      `/projects/${encodeURIComponent(projectID)}/worktrees?${new URLSearchParams({ directory })}`,
      { method: 'DELETE' },
    ),
  /** Moves an empty chat into a new detached worktree started from `branch`. */
  startWorktree: (id: string, branch?: string) =>
    nativeRequest<SessionInfo>(`${sessionPath(id)}/worktree`, post({ branch })),
  session: (id: string, signal: AbortSignal) =>
    nativeRequest<SessionInfo>(sessionPath(id), { signal }),
  viewSession: (id: string, idle: number) =>
    nativeRequest<{ ok: true }>(`${sessionPath(id)}/view`, post({ idle })),
  unreadSession: (id: string, input: z.infer<typeof sessionUnreadSchema>) =>
    nativeRequest<{ unread: string | null }>(`${sessionPath(id)}/unread`, post(input)),
  muteSession: (id: string, muted: boolean) =>
    nativeRequest<{ muted: boolean }>(`${sessionPath(id)}/mute`, post({ muted })),
  focusSession: (id: string, action: SessionFocusAction, pinned?: number) =>
    nativeRequest<{ pinned: number | null; done: number | null }>(
      `${sessionPath(id)}/focus`,
      post({ action, pinned }),
    ),
  attention: (directories: string[], signal: AbortSignal) =>
    nativeRequest<SessionAttention>(
      `/attention?${new URLSearchParams(directories.map((directory) => ['directory', directory]))}`,
      { signal },
    ),
  subagents: (id: string, cursor: string | undefined, signal: AbortSignal) =>
    nativeRequest<SessionListOutput>(
      `${sessionPath(id)}/subagents${cursor ? `?${new URLSearchParams({ cursor })}` : ''}`,
      { signal },
    ),
  sideChats: (id: string, signal: AbortSignal) =>
    nativeRequest<SessionInfo[]>(`${sessionPath(id)}/side-chats`, { signal }),
  createSideChat: (id: string) =>
    nativeRequest<SessionInfo>(`${sessionPath(id)}/side-chats`, {
      ...post(),
      signal: AbortSignal.timeout(60_000),
    }),
  deleteSideChat: (id: string, sideID: string) =>
    nativeRequest<{ ok: true }>(`${sessionPath(id)}/side-chats/${encodeURIComponent(sideID)}`, {
      method: 'DELETE',
    }),
  sideChatPlugin: (directory: string | undefined, signal: AbortSignal) =>
    nativeRequest<SideChatPluginStatus>(
      `/side-chat-plugin${directory ? `?${new URLSearchParams({ directory })}` : ''}`,
      { signal },
    ),
  installSideChatPlugin: () => nativeRequest<{ ok: true }>('/side-chat-plugin', { method: 'PUT' }),
  removeSideChatPlugin: () =>
    nativeRequest<{ ok: true }>('/side-chat-plugin', { method: 'DELETE' }),
  canvasPlugin: (directory: string | undefined, signal: AbortSignal) =>
    nativeRequest<SideChatPluginStatus>(
      `/canvas-plugin${directory ? `?${new URLSearchParams({ directory })}` : ''}`,
      { signal },
    ),
  installCanvasPlugin: () => nativeRequest<{ ok: true }>('/canvas-plugin', { method: 'PUT' }),
  removeCanvasPlugin: () => nativeRequest<{ ok: true }>('/canvas-plugin', { method: 'DELETE' }),
  canvases: (signal: AbortSignal) => nativeRequest<CanvasInfo[]>('/canvases', { signal }),
  canvas: (id: string, signal: AbortSignal) =>
    nativeRequest<CanvasSource>(canvasPath(id), { signal }),
  canvasData: (id: string, signal: AbortSignal) =>
    nativeRequest<{ values: CanvasData; errors: string[] }>(`${canvasPath(id)}/data`, { signal }),
  writeCanvasValue,
  deleteCanvas: (id: string) => nativeRequest<{ ok: true }>(canvasPath(id), { method: 'DELETE' }),
  automations: (search: string, signal: AbortSignal) =>
    nativeRequest<AutomationRow[]>(
      `/automations${search ? `?${new URLSearchParams({ search })}` : ''}`,
      { signal },
    ),
  automation: (id: string, signal: AbortSignal) =>
    nativeRequest<Automation>(`/automations/${encodeURIComponent(id)}`, { signal }),
  automationRuns: (id: string, sessionID: string, signal: AbortSignal) =>
    nativeRequest<AutomationRun[]>(
      `/automations/${encodeURIComponent(id)}/runs?${new URLSearchParams({ sessionID })}`,
      { signal },
    ),
  automationDraft: (directory: string | undefined, signal: AbortSignal) =>
    nativeRequest<{ directory: string | null }>(
      `/automations/draft${directory ? `?${new URLSearchParams({ directory })}` : ''}`,
      { signal },
    ),
  sessionAutomations: (sessionID: string, signal: AbortSignal) =>
    nativeRequest<AutomationSummary[]>(`/automations?${new URLSearchParams({ sessionID })}`, {
      signal,
    }),
  changeAutomation: (id: string, change: AutomationChange) => {
    const path = `/automations/${encodeURIComponent(id)}`;
    if (typeof change === 'object')
      return nativeRequest<Automation>(path, { method: 'PATCH', body: JSON.stringify(change) });
    if (change === 'delete') return nativeRequest<{ ok: true }>(path, { method: 'DELETE' });
    return nativeRequest<Automation>(`${path}/${change}`, {
      method: 'POST',
      signal: AbortSignal.timeout(600_000),
    });
  },
  apps: (signal: AbortSignal) => nativeRequest<AppInfo[]>('/apps', { signal }),
  appRuns: (id: string, signal: AbortSignal) =>
    nativeRequest<AppRun[]>(`/apps/${encodeURIComponent(id)}/runs`, { signal }),
  appModel: (id: string, signal: AbortSignal) =>
    nativeRequest<AppModel>(`/apps/${encodeURIComponent(id)}/model`, { signal }),
  setAppModel: (id: string, model: ModelRef | null) =>
    nativeRequest<{ ok: true }>(`/apps/${encodeURIComponent(id)}/model`, {
      method: 'PUT',
      body: JSON.stringify({ model }),
    }),
  setAppIcon: (id: string, icon: CanvasIcon | null) =>
    nativeRequest<{ ok: true }>(`/apps/${encodeURIComponent(id)}/icon`, {
      method: 'PUT',
      body: JSON.stringify({ icon }),
    }),
  canvasFiles: (id: string, signal: AbortSignal) =>
    nativeRequest<CanvasFiles>(`${canvasPath(id)}/files`, { signal }),
  /** Runs a server.ts function; agent sessions inside it can take a long time. */
  callCanvasFunction: (id: string, name: string, args: unknown[]) =>
    nativeRequest<{ value: unknown }>(`${canvasPath(id)}/functions/${encodeURIComponent(name)}`, {
      ...post({ args }),
      signal: new AbortController().signal,
    }),
  tasksPlugin: (signal: AbortSignal) =>
    nativeRequest<TasksPluginStatus>('/tasks/plugin', { signal }),
  installTasksPlugin: () => nativeRequest<{ ok: true }>('/tasks/plugin', { method: 'PUT' }),
  tasks: (signal: AbortSignal) => nativeRequest<Task[]>('/tasks', { signal }),
  createTask: (input: TaskCreate) => nativeRequest<Task>('/tasks', post(input)),
  updateTask: (id: string, input: TaskUpdate) =>
    nativeRequest<Task>(`/tasks/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(input),
    }),
  /** Starts an agent on the task in a new chat in its project; the task links the chat. */
  startTask: (id: string, model?: ModelRef) =>
    nativeRequest<{ task: Task; session: SessionInfo }>(
      `/tasks/${encodeURIComponent(id)}/start`,
      post({ model }),
    ),
  deleteTask: (id: string) =>
    nativeRequest<{ ok: true }>(`/tasks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  usageLimits: (signal: AbortSignal) => nativeRequest<UsageLimits>('/usage/limits', { signal }),
  usageStats: (
    input: { period: UsagePeriod; project?: string; timeZone: string },
    signal: AbortSignal,
  ) =>
    nativeRequest<UsageStats>(
      `/usage/stats?${new URLSearchParams({
        period: input.period,
        timeZone: input.timeZone,
        ...(input.project ? { project: input.project } : {}),
      })}`,
      { signal },
    ),
  remote: (signal: AbortSignal) => nativeRequest<RemoteStatus>('/remote', { signal }),
  configureRemote: (config: RemoteConfig) =>
    nativeRequest<RemoteStatus>('/remote', { method: 'PUT', body: JSON.stringify(config) }),
  createPairCode: () => nativeRequest<RemotePairCode>('/remote/codes', post()),
  revokeDevice: (id: string) =>
    nativeRequest<{ ok: true }>(`/remote/devices/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  active: (signal: AbortSignal) =>
    nativeRequest<Record<string, SessionActive>>('/sessions/active', { signal }),
  messages: (id: string, cursor: string | undefined, signal: AbortSignal) =>
    nativeRequest<SessionMessagesResponse>(
      `${sessionPath(id)}/messages${cursor ? `?${new URLSearchParams({ cursor })}` : ''}`,
      { signal },
    ),
  inbox: (id: string, signal: AbortSignal) =>
    nativeRequest<SessionInboxInfo[]>(`${sessionPath(id)}/inbox`, { signal }),
  prompt: (
    id: string,
    input: {
      text: string;
      model?: ModelRef;
      files?: PromptFiles;
      command?: string;
      skill?: string;
      mentions?: PromptMention[];
      annotations?: MessageAnnotations;
    },
  ) => nativeRequest<SessionInboxUser | null>(`${sessionPath(id)}/prompt`, post(input)),
  interrupt: (id: string) => nativeRequest(`${sessionPath(id)}/interrupt`, post()),
  background: (id: string) => nativeRequest<{ ok: true }>(`${sessionPath(id)}/background`, post()),
  permissions: (id: string, signal: AbortSignal) =>
    nativeRequest<PermissionRequest[]>(`${sessionPath(id)}/permissions`, { signal }),
  sessionAccess: (id: string, mode: z.infer<typeof sessionAccessSchema>['mode']) =>
    nativeRequest<{ ok: true }>(`${sessionPath(id)}/access`, post({ mode })),
  replyPermission: (id: string, requestID: string, decision: PermissionReply) =>
    nativeRequest(
      `${sessionPath(id)}/permissions/${encodeURIComponent(requestID)}`,
      post({ decision }),
    ),
  forms: (id: string, signal: AbortSignal) =>
    nativeRequest<FormInfo[]>(`${sessionPath(id)}/forms`, { signal }),
  replyForm: (id: string, formID: string, answer: FormAnswer) =>
    nativeRequest(`${sessionPath(id)}/forms/${encodeURIComponent(formID)}`, post({ answer })),
  cancelForm: (id: string, formID: string) =>
    nativeRequest(`${sessionPath(id)}/forms/${encodeURIComponent(formID)}`, { method: 'DELETE' }),
  connection: (signal?: AbortSignal) => request('/connection', connectionSchema, { signal }),
  connect: () => request('/connection', connectionSchema, { method: 'POST' }),
  project: (directory: string) =>
    request('/projects/resolve', projectSchema, {
      method: 'POST',
      body: JSON.stringify({ directory }),
    }),
  folders: (path: string, signal: AbortSignal) =>
    request(`/folders?${new URLSearchParams({ path })}`, folderListSchema, { signal }),
  sessions: (
    scope: { directory: string } | { project: string },
    cursor: string | undefined,
    signal: AbortSignal,
  ) => {
    const query = new URLSearchParams(scope);
    if (cursor) query.set('cursor', cursor);
    return request(`/sessions?${query}`, sessionPageSchema, { signal });
  },
  /** All projects' root threads. Search ranks titles before messages; empty lists everything. */
  searchSessions: (search: string, cursor: string | undefined, signal: AbortSignal) => {
    const query = new URLSearchParams({ search });
    if (cursor) query.set('cursor', cursor);
    return request(`/session-search?${query}`, sessionPageSchema, { signal });
  },
};
