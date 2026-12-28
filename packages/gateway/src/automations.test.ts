import { expect, it } from 'vitest';
import { recentRuns } from './automations';

it('associates a chat outcome only with its own automation turn', () => {
  const run = (number: number, created: number) => ({
    type: 'synthetic' as const,
    id: `msg_${number}`,
    time: { created },
    text: 'private',
    metadata: { automation: { id: 'aut_a', run: number, dueAt: created - 1, late: false } },
  });
  const history = recentRuns(
    [
      { type: 'idle', id: 'msg_last', time: { created: 80 }, outcome: 'failed' },
      { type: 'user', id: 'msg_user', time: { created: 70 }, text: 'unrelated' },
      run(2, 50),
      { type: 'idle', id: 'msg_earlier', time: { created: 40 }, outcome: 'succeeded' },
      run(1, 10),
    ],
    'aut_a',
  );
  expect(history).toMatchObject([
    { run: 2, outcome: undefined, duration: undefined },
    { run: 1, outcome: 'succeeded', duration: 30, messageID: 'msg_1' },
  ]);
  expect(JSON.stringify(history)).not.toContain('private');
});
