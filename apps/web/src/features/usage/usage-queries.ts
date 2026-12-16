import { queryOptions } from '@tanstack/react-query';
import { api } from '../../lib/api';

/**
 * Plan limits. The app loads them once connected so Usage opens on them at once; opening the
 * page shows what's loaded and checks again in the background.
 */
export const usageLimitsQuery = queryOptions({
  queryKey: ['usage-limits'],
  queryFn: ({ signal }) => api.usageLimits(signal),
  staleTime: 60_000,
  // Kept while Usage is closed, so the preloaded answer is still there when it opens.
  gcTime: Infinity,
});
