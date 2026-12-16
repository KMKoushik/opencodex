import { useQueries } from '@tanstack/react-query';
import { requestQueries } from '../chat/use-chat';
import { useRunningSubagents } from './running-subagents';

export type SubagentAttention = 'permission' | 'question' | 'error' | null;

/** The tray, parent dock and open reader observe the same per-session requests. */
export function useSubagentActivity(sessionID: string, live: boolean) {
  const running = useRunningSubagents(sessionID);
  const requests = running.items.map((item) => requestQueries(item.id, live));
  const permissions = useQueries({
    queries: requests.map((request) => request.permissions),
  });
  const questions = useQueries({ queries: requests.map((request) => request.forms) });
  const attention = questions.map((question, index): SubagentAttention => {
    const permission = permissions[index];
    if (permission?.isError || question.isError) return 'error';
    if (permission?.data?.length) return 'permission';
    return question.data?.length ? 'question' : null;
  });
  return { ...running, attention, forms: questions.flatMap((query) => query.data ?? []) };
}
