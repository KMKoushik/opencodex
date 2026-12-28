import { useEffect, useState } from 'react';
import { useQuery, useQueryClient, type InfiniteData } from '@tanstack/react-query';
import {
  sideChatIDs,
  type OpenCodeEvent,
  type SessionInfo,
  type SessionListOutput,
} from '@opencodex/contracts';
import { api } from '../../lib/api';
import { updateStream, type LivePart } from '../chat/stream';
import { updateSessionViewed } from '../sessions/viewed';
import type { SubagentCost } from '../session-panel/session-cost';
import { updateSessionMetadata } from '../sessions/metadata';
import { notifySession } from '../notifications/notifications';
import type { CanvasData, CanvasEvent } from '@opencodex/contracts/canvas';
import { appsKey, canvasDataKey, canvasFilesKey, canvasSourceKey } from '../canvas/canvas-context';

export function useEvents(enabled: boolean) {
  const client = useQueryClient();
  const [live, setLive] = useState(false);
  useQuery({
    queryKey: ['active'],
    queryFn: ({ signal }) => api.active(signal),
    enabled,
    refetchInterval: enabled && !live ? 5_000 : false,
    // One recovery poller for sidebar and chat, without rerendering the app shell.
    notifyOnChangeProps: [],
  });
  useEffect(() => {
    if (!enabled) return;
    const events = new EventSource('/api/events');
    let timer: ReturnType<typeof setTimeout> | undefined;
    let frame: number | undefined;
    const pending = new Map<string, LivePart[]>();
    const flushParts = () => {
      frame = undefined;
      for (const [id, parts] of pending) {
        const key = ['chat', id, 'stream'];
        if (client.getQueryCache().find({ queryKey: key, exact: true })?.getObserversCount())
          client.setQueryData(key, parts);
      }
      pending.clear();
    };
    const changed = new Set<string>();
    const costChanged = new Set<string>();
    const requestsChanged = new Set<string>();
    const refreshSubagents = (ids: ReadonlySet<string>) =>
      client.invalidateQueries({
        queryKey: ['subagents'],
        predicate: (query) =>
          ids.has(String(query.queryKey[1])) ||
          Boolean(
            (query.state.data as InfiniteData<SessionListOutput> | undefined)?.pages.some((page) =>
              page.data.some((session) => ids.has(session.id)),
            ),
          ),
      });
    let workspaceTimer: ReturnType<typeof setTimeout> | undefined;
    const workspaceChanged = new Map<string | undefined, Set<string>>();
    const refreshWorkspace = (directory: string | undefined, resources: string[]) => {
      const changed = workspaceChanged.get(directory) ?? new Set<string>();
      for (const resource of resources) changed.add(resource);
      workspaceChanged.set(directory, changed);
      if (workspaceTimer) return;
      workspaceTimer = setTimeout(() => {
        workspaceTimer = undefined;
        void client.invalidateQueries({
          queryKey: ['workspace'],
          predicate: (query) => {
            const resource = String(query.queryKey[1]);
            const directory = String(query.queryKey[2]);
            return Boolean(
              workspaceChanged.get(undefined)?.has(resource) ||
              workspaceChanged.get(directory)?.has(resource),
            );
          },
        });
        workspaceChanged.clear();
      }, 500);
    };
    let tasksTimer: ReturnType<typeof setTimeout> | undefined;
    // An agent may change several tasks in a row; refetch the board once.
    const refreshTasks = () => {
      if (tasksTimer) return;
      tasksTimer = setTimeout(() => {
        tasksTimer = undefined;
        void client.invalidateQueries({ queryKey: ['tasks'] });
      }, 250);
    };
    const refresh = () => {
      if (timer) return;
      timer = setTimeout(() => {
        timer = undefined;
        void client.invalidateQueries({ queryKey: ['sessions'] });
        void client.invalidateQueries({ queryKey: ['projects'] });
        void client.invalidateQueries({ queryKey: ['active'] });
        if (requestsChanged.size) void client.invalidateQueries({ queryKey: ['attention'] });
        void refreshSubagents(changed);
        if (costChanged.size)
          void client.invalidateQueries({
            queryKey: ['session-cost'],
            predicate: (query) =>
              costChanged.has(String(query.queryKey[1])) ||
              Boolean(
                (query.state.data as SubagentCost[] | undefined)?.some((session) =>
                  costChanged.has(session.id),
                ),
              ),
          });
        for (const id of changed)
          void client.invalidateQueries({
            queryKey: ['chat', id],
            predicate: ({ queryKey: [, , resource] }) =>
              resource !== 'stream' &&
              (requestsChanged.has(id) || (resource !== 'forms' && resource !== 'permissions')),
          });
        requestsChanged.clear();
        changed.clear();
        costChanged.clear();
      }, 250);
    };
    let canvasTimer: ReturnType<typeof setTimeout> | undefined;
    const canvasSources = new Set<string>();
    const canvasData = new Set<string>();
    let apps = false;
    // The agent writes a canvas file by file; refetch each changed snapshot once.
    const refreshCanvases = () => {
      if (canvasTimer) return;
      canvasTimer = setTimeout(() => {
        canvasTimer = undefined;
        for (const id of canvasSources) {
          void client.invalidateQueries({ queryKey: canvasSourceKey(id), exact: true });
          void client.invalidateQueries({ queryKey: canvasFilesKey(id), exact: true });
        }
        for (const id of canvasData)
          void client.invalidateQueries({ queryKey: canvasDataKey(id), exact: true });
        if (apps) void client.invalidateQueries({ queryKey: appsKey });
        apps = false;
        canvasSources.clear();
        canvasData.clear();
      }, 100);
    };
    events.addEventListener('canvas', (message: MessageEvent<string>) => {
      const event: CanvasEvent = JSON.parse(message.data);
      if (event.type === 'list' || event.type === 'app') {
        if (event.type === 'list') void client.invalidateQueries({ queryKey: ['canvases'] });
        void client.invalidateQueries({ queryKey: appsKey });
        return;
      }
      if (event.type === 'data') {
        const values = client.getQueryData<{ values: CanvasData }>(canvasDataKey(event.id))?.values;
        // Writes from this window already updated the snapshot.
        if (!values || (values[event.key]?.rev ?? null) === event.rev) return;
        canvasData.add(event.id);
      } else {
        canvasSources.add(event.id);
        apps = true;
      }
      refreshCanvases();
    });
    events.addEventListener('ready', () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
      pending.clear();
      setLive(true);
      void client.invalidateQueries({ queryKey: ['workspace'] });
      void client.invalidateQueries({ queryKey: ['worktrees'] });
      void client.invalidateQueries({ queryKey: ['subagents'] });
      void client.invalidateQueries({ queryKey: ['side-chats'] });
      void client.invalidateQueries({ queryKey: ['session-cost'] });
      void client.invalidateQueries({ queryKey: ['attention'] });
      // Subscriptions are live-only. Refetch after every reconnect to recover missed changes.
      void client.invalidateQueries({ queryKey: ['connection'] });
      void client.invalidateQueries({ queryKey: ['automations'] });
      void client.invalidateQueries({ queryKey: ['models'] });
      void client.invalidateQueries({ queryKey: ['tasks'] });
      void client.invalidateQueries({ queryKey: ['canvas'] });
      void client.invalidateQueries({ queryKey: ['canvases'] });
      void client.invalidateQueries({ queryKey: appsKey });
      client.setQueriesData<LivePart[]>(
        { queryKey: ['chat'], predicate: (query) => query.queryKey[2] === 'stream' },
        [],
      );
      client.setQueriesData(
        { queryKey: ['chat'], predicate: (query) => query.queryKey[2] === 'execution-error' },
        null,
      );
      void client.invalidateQueries({
        queryKey: ['chat'],
        predicate: (query) => query.queryKey[2] !== 'stream',
      });
      refresh();
    });
    events.addEventListener('opencode', (message: MessageEvent<string>) => {
      const event: OpenCodeEvent = JSON.parse(message.data);
      if (event.type === 'session.viewed') {
        updateSessionViewed(client, event.data.sessionID, event.data.idle);
        return;
      }
      if (event.type === 'session.usage.updated') {
        const { sessionID, cost, tokens } = event.data;
        client.setQueryData<SessionInfo>(['chat', sessionID, 'info'], (session) =>
          session ? { ...session, cost, tokens } : undefined,
        );
        // Native cumulative usage updates change cost without refetching the tree
        // or any transcripts on every completed provider step.
        client.setQueriesData<SubagentCost[]>(
          {
            queryKey: ['session-cost'],
            predicate: (query) =>
              Boolean(
                (query.state.data as SubagentCost[] | undefined)?.some(
                  (session) => session.id === sessionID,
                ),
              ),
          },
          (sessions) =>
            sessions?.map((session) => (session.id === sessionID ? { ...session, cost } : session)),
        );
        return;
      }
      if (event.type === 'session.metadata.updated') {
        updateSessionMetadata(client, event.data.sessionID, event.data.metadata);
        // Another client started or deleted a side chat of this main chat.
        const key = ['side-chats', event.data.sessionID];
        const listed = client.getQueryData<SessionInfo[]>(key);
        if (
          listed &&
          listed.map((session) => session.id).join() !==
            sideChatIDs({ metadata: event.data.metadata }).join()
        )
          void client.invalidateQueries({ queryKey: key, exact: true });
        return;
      }
      if (event.type.startsWith('rpc.opencodex.tasks.')) {
        refreshTasks();
        return;
      }
      const directory = 'location' in event ? event.location?.directory : undefined;
      if (event.type === 'worktree.updated' || event.type === 'worktree.resolved') {
        void client.invalidateQueries({ queryKey: ['worktrees', event.data.projectID] });
        void client.invalidateQueries({ queryKey: ['projects'] });
        return;
      }
      if (event.type.startsWith('pty.')) {
        refreshWorkspace(directory, ['terminals']);
        return;
      }
      if (event.type.startsWith('shell.')) {
        refreshWorkspace(directory, ['shells']);
        return;
      }
      if (event.type === 'filesystem.changed' || event.type === 'vcs.branch.updated') {
        refreshWorkspace(directory, ['vcs', 'diff', 'file', 'files']);
        return;
      }
      if (event.type === 'mcp.status.changed') {
        refreshWorkspace(directory, ['mcp']);
        return;
      }
      if (event.type === 'command.updated' || event.type === 'skill.updated') {
        refreshWorkspace(directory, ['skills', 'commands', 'automation-command']);
        return;
      }
      if (event.type === 'config.updated') {
        refreshWorkspace(directory, ['mcp', 'skills', 'commands', 'automation-command']);
      }
      if (
        /^(model|provider|credential|config|agent)\./.test(event.type) ||
        event.type === 'models-dev.refreshed'
      ) {
        void client.invalidateQueries({ queryKey: ['models'] });
        return;
      }
      if (event.type === 'session.permissions') {
        void client.invalidateQueries({ queryKey: ['chat', event.data.sessionID, 'info'] });
        void refreshSubagents(new Set([event.data.sessionID]));
        return;
      }
      if (event.type === 'session.model.selected' || event.type === 'session.agent.selected') {
        void client.invalidateQueries({ queryKey: ['chat', event.data.sessionID, 'info'] });
        void client.invalidateQueries({ queryKey: ['sessions'] });
        void refreshSubagents(new Set([event.data.sessionID]));
        return;
      }
      if (event.type === 'session.created' && event.data.parentID) {
        changed.add(event.data.parentID);
        costChanged.add(event.data.parentID);
      }
      if (event.type === 'session.deleted') {
        const deleted = event.data.sessionID;
        costChanged.add(deleted);
        void client.invalidateQueries({
          queryKey: ['side-chats'],
          predicate: (query) =>
            Boolean(
              (query.state.data as SessionInfo[] | undefined)?.some(
                (session) => session.id === deleted,
              ),
            ),
        });
      }
      if (event.type === 'session.execution.succeeded' || event.type === 'session.execution.failed')
        void notifySession(
          client,
          'reply',
          event.data.sessionID,
          event.type === 'session.execution.failed',
        );
      else if (event.type === 'form.created')
        void notifySession(client, 'question', event.data.form.sessionID);
      else if (event.type === 'permission.asked')
        void notifySession(client, 'permission', event.data.sessionID);
      const data = 'data' in event ? event.data : undefined;
      const id =
        data && 'sessionID' in data && typeof data.sessionID === 'string'
          ? data.sessionID
          : event.type === 'form.created'
            ? event.data.form.sessionID
            : undefined;
      if (id) {
        if (event.type.startsWith('permission.') || event.type.startsWith('form.'))
          requestsChanged.add(id);
        const key = ['chat', id, 'stream'];
        const query = client.getQueryCache().find({ queryKey: key, exact: true });
        if (query?.getObserversCount()) {
          const parts = pending.get(id) ?? client.getQueryData<LivePart[]>(key) ?? [];
          const next = updateStream(parts, event);
          if (next !== parts) {
            pending.set(id, next);
            if (frame === undefined) frame = requestAnimationFrame(flushParts);
          }
          if (event.type === 'session.execution.failed')
            client.setQueryData(['chat', id, 'execution-error'], event.data.error.message);
          if (event.type === 'session.execution.started')
            client.setQueryData(['chat', id, 'execution-error'], null);
        }
        changed.add(id);
      }
      // Token deltas update only the overlay, never refetch entire transcripts per token.
      if (!event.type.endsWith('.delta') && event.type !== 'session.tool.progress') refresh();
    });
    const unavailable = () => {
      setLive(false);
      void client.invalidateQueries({ queryKey: ['connection'] });
    };
    events.addEventListener('unavailable', unavailable);
    events.onerror = unavailable;
    return () => {
      events.close();
      clearTimeout(timer);
      clearTimeout(workspaceTimer);
      clearTimeout(tasksTimer);
      clearTimeout(canvasTimer);
      if (frame !== undefined) cancelAnimationFrame(frame);
      setLive(false);
    };
  }, [client, enabled]);
  return enabled && live;
}
