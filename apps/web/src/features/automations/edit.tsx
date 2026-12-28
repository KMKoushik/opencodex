import { useState, type ReactNode } from 'react';
import type { Automation, AutomationChange } from '@opencodex/contracts';
import { Dialog } from '../../components/ui/dialog';
import { Button } from '../../components/ui/button';
import { actionBody } from './navigation';

const units = { seconds: 1, minutes: 60, hours: 3600, days: 86400 };
const weekdays = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
type Kind = 'Once' | 'Interval' | 'Days' | 'Cron';

function localTime(at: number) {
  const date = new Date(at);
  return new Date(at - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}

function schedule(job: Automation) {
  const t = job.trigger;
  const cron = t.type === 'cron' ? t.cron : '0 9 * * 1-5';
  const daily = /^(\d{1,2}) (\d{1,2}) \* \* (\*|[0-6](?:[-,][0-6])*)$/.exec(cron);
  const days = weekdays.flatMap((_, day) =>
    daily?.[3]?.split(',').some((range) => {
      const [a, b = a] = range.split('-').map(Number);
      return range === '*' || (day >= a! && day <= b!);
    })
      ? [day]
      : [],
  );
  const interval = t.type === 'every' ? /^(\d+) (second|minute|hour|day)s?$/.exec(t.every) : null;
  const kind: Kind =
    t.type === 'at' ? 'Once' : t.type === 'every' ? 'Interval' : daily ? 'Days' : 'Cron';
  return {
    kind,
    cron,
    days,
    unit: interval ? `${interval[2]}s` : 'hours',
    count: interval?.[1] ?? '1',
    time: daily ? `${daily[2]!.padStart(2, '0')}:${daily[1]!.padStart(2, '0')}` : '09:00',
    once:
      t.type === 'at' && job.nextDueAt
        ? localTime(job.nextDueAt)
        : t.type === 'at' && Number.isFinite(Date.parse(t.at))
          ? localTime(Date.parse(t.at))
          : localTime(Date.now() + 3600000),
  };
}

function triggerChange(
  job: Automation,
  value: ReturnType<typeof schedule>,
  now: number,
): Automation['trigger'] | string {
  const tz = job.trigger.type === 'event' ? undefined : job.trigger.tz;
  switch (value.kind) {
    case 'Once': {
      const at = Date.parse(value.once);
      if (!Number.isFinite(at)) return 'Pick a date and time';
      if (at <= now) return 'Pick a time in the future';
      return { type: 'at', at: new Date(at).toISOString(), tz };
    }
    case 'Interval': {
      const n = Number(value.count);
      const seconds = units[value.unit as keyof typeof units] * n;
      if (!Number.isSafeInteger(n) || n < 1) return 'Enter a positive whole number';
      if (seconds < (job.action.type === 'code' ? 15 : 60))
        return job.action.type === 'code'
          ? 'Run it at most every 15 seconds'
          : 'Run it at most once a minute';
      return { type: 'every', every: `${n} ${n === 1 ? value.unit.slice(0, -1) : value.unit}`, tz };
    }
    case 'Days': {
      if (!value.days.length) return 'Pick at least one day';
      if (!value.time) return 'Pick a time';
      const [hour, minute] = value.time.split(':').map(Number);
      return {
        type: 'cron',
        cron: `${minute} ${hour} * * ${value.days.length === 7 ? '*' : value.days.join(',')}`,
        tz,
      };
    }
    case 'Cron':
      return value.cron.trim()
        ? { type: 'cron', cron: value.cron.trim(), tz }
        : 'Enter a cron expression';
  }
}

export function EditAutomation({
  job,
  close,
  save,
  saving,
  error,
}: {
  job: Automation;
  close: () => void;
  save: (change: AutomationChange) => void;
  saving: boolean;
  error: ReactNode;
}) {
  const { action } = job;
  const watch = job.trigger.type === 'event';
  const [original] = useState(() => schedule(job));
  const [opened, setOpened] = useState(Date.now);
  const [value, setValue] = useState(original);
  const [name, setName] = useState(job.name);
  const [body, setBody] = useState(actionBody(action));
  const initialEnd = job.expires ? localTime(job.expires) : null;
  const [end, setEnd] = useState(initialEnd);
  const [discard, setDiscard] = useState(false);
  const changed = body !== actionBody(action);
  const whenChanged = !watch && JSON.stringify(original) !== JSON.stringify(value);
  const dirty = changed || whenChanged || name.trim() !== job.name || end !== initialEnd;
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const update = (patch: Partial<typeof value>) => setValue({ ...value, ...patch });
  const cancel = () => (dirty ? setDiscard(true) : close());
  function changes(now: number): AutomationChange | { problem: string } {
    const patch: AutomationChange = {};
    if (!name.trim()) return { problem: 'Enter a name' };
    if (!body.trim()) return { problem: "This can't be empty" };
    if (name.trim() !== job.name) patch.name = name.trim();
    if (changed)
      patch.action =
        action.type === 'code'
          ? { ...action, code: body }
          : action.type === 'shell'
            ? { ...action, command: body }
            : { ...action, prompt: body };
    if (whenChanged) {
      const trigger = triggerChange(job, value, now);
      if (typeof trigger === 'string') return { problem: trigger };
      patch.trigger = trigger;
    }
    if (end !== initialEnd) {
      if (end !== null && !(Date.parse(end) > now)) return { problem: 'Pick a time in the future' };
      patch.expires = end ? new Date(end).toISOString() : false;
    }
    return patch;
  }
  const patch = changes(opened);
  const problem = typeof patch === 'object' && 'problem' in patch ? patch.problem : null;
  return (
    <Dialog
      title="Edit automation"
      className="auto-edit"
      onClose={close}
      onRequestClose={cancel}
      busy={saving}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          const now = Date.now();
          setOpened(now);
          const next = changes(now);
          if (dirty && !saving && !discard && typeof next === 'object' && !('problem' in next))
            save(next);
        }}
      >
        <fieldset disabled={saving || discard}>
          <label>
            Name
            <input value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label>
            {action.type === 'code' ? 'Script' : action.type === 'shell' ? 'Command' : 'Prompt'}
            <textarea
              rows={5}
              readOnly={watch}
              spellCheck={action.type === 'prompt'}
              value={body}
              onChange={(e) => setBody(e.target.value)}
            />
          </label>
          {changed && (action.type !== 'prompt' || action.to?.subagent) && (
            <p>
              A changed script, command or subagent prompt may need approval in its session. Without
              it, the save is refused.
            </p>
          )}
          {watch ? (
            <>
              <strong>{job.schedule}</strong>
              <p>
                To change the event or what it does, ask in the session that created this watch.
              </p>
            </>
          ) : (
            <>
              <label>
                Schedule
                <select
                  value={value.kind}
                  onChange={(e) => update({ kind: e.target.value as Kind })}
                >
                  {['Once', 'Interval', 'Days', 'Cron'].map((k) => (
                    <option key={k}>{k}</option>
                  ))}
                </select>
              </label>
              {value.kind === 'Once' && (
                <label>
                  Once · {zone}
                  <input
                    type="datetime-local"
                    value={value.once}
                    onChange={(e) => update({ once: e.target.value })}
                  />
                </label>
              )}
              {value.kind === 'Interval' && (
                <div>
                  Every
                  <input
                    aria-label="Interval"
                    type="number"
                    min={1}
                    value={value.count}
                    onChange={(e) => update({ count: e.target.value })}
                  />
                  <select
                    aria-label="Interval unit"
                    value={value.unit}
                    onChange={(e) => update({ unit: e.target.value })}
                  >
                    {Object.keys(units)
                      .filter(
                        (u) =>
                          u !== 'seconds' || action.type === 'code' || original.unit === 'seconds',
                      )
                      .map((u) => (
                        <option key={u}>{u}</option>
                      ))}
                  </select>
                </div>
              )}
              {value.kind === 'Days' && (
                <>
                  <div>
                    {weekdays.map((day, i) => (
                      <Button
                        key={day}
                        size="sm"
                        variant={value.days.includes(i) ? 'primary' : 'secondary'}
                        aria-pressed={value.days.includes(i)}
                        onClick={() =>
                          update({
                            days: value.days.includes(i)
                              ? value.days.filter((d) => d !== i)
                              : [...value.days, i].sort(),
                          })
                        }
                      >
                        {day}
                      </Button>
                    ))}
                  </div>
                  <label>
                    Time · {job.tz}
                    <input
                      type="time"
                      value={value.time}
                      onChange={(e) => update({ time: e.target.value })}
                    />
                  </label>
                </>
              )}
              {value.kind === 'Cron' && (
                <>
                  <label>
                    Cron
                    <input value={value.cron} onChange={(e) => update({ cron: e.target.value })} />
                  </label>
                  <p>Minute, hour, day of the month, month and weekday, in {job.tz}</p>
                </>
              )}
            </>
          )}
          <strong>Ends</strong>
          {end === null ? (
            <div>
              <p>Runs until you delete it</p>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setEnd(localTime(Date.now() + 86400000))}
              >
                Add end date
              </Button>
            </div>
          ) : (
            <div>
              <input
                aria-label="Ends"
                type="datetime-local"
                value={end}
                onChange={(e) => setEnd(e.target.value)}
              />
              {zone}
              <Button variant="ghost" size="sm" onClick={() => setEnd(null)}>
                Remove
              </Button>
            </div>
          )}
        </fieldset>
        {problem && (
          <p className="text-error" role="alert">
            {problem}
          </p>
        )}
        {error}
        <div className="dialog-actions">
          {discard ? (
            <>
              <strong>Discard your changes?</strong>
              <Button variant="ghost" onClick={() => setDiscard(false)}>
                Keep editing
              </Button>
              <Button className="auto-danger" variant="secondary" onClick={close}>
                Discard
              </Button>
            </>
          ) : (
            <>
              <Button variant="ghost" disabled={saving} onClick={cancel}>
                Cancel
              </Button>
              <Button type="submit" disabled={saving || !dirty || !!problem}>
                {saving ? 'Saving…' : 'Save'}
              </Button>
            </>
          )}
        </div>
      </form>
    </Dialog>
  );
}
