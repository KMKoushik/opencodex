import { useContext } from 'react';
import { useQuery } from '@tanstack/react-query';
import { api, GatewayRequestError } from '../../lib/api';
import { AutomationNavigation } from './navigation';

// Only the mounted chat observes this query. TanStack pauses the interval in hidden windows.
export function useSessionAutomations(sessionID: string) {
  const onOpen = useContext(AutomationNavigation);
  const jobs = useQuery({
    queryKey: ['automations', 'session', sessionID],
    enabled: Boolean(onOpen) && sessionID.startsWith('ses_'),
    queryFn: ({ signal }) => api.sessionAutomations(sessionID, signal),
    staleTime: 5_000,
    retry: false,
    refetchInterval: ({ state }) =>
      state.error instanceof GatewayRequestError && state.error.status === 422 ? false : 30_000,
  });
  return onOpen && jobs.data?.length ? { items: jobs.data, onOpen } : null;
}
