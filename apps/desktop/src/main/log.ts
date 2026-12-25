import { existsSync, mkdirSync, renameSync, writeFileSync } from 'node:fs';
import { appendFile, mkdir, readFile, rename, stat } from 'node:fs/promises';
import { release } from 'node:os';
import { join } from 'node:path';

const FILE_BYTES = 4 * 1024 * 1024;
const BUFFER_BYTES = 256 * 1024;
const TAIL_LINES = 100;
const password = process.env.OPENCODE_PASSWORD;

function redact(value: string) {
  return (password ? value.replaceAll(password, '[redacted]') : value)
    .replace(
      /(?:authorization|cookie|password|token|secret|api[_-]?key)["']?\s*[:=]\s*[^\r\n]*/gi,
      '[redacted]',
    )
    .replace(/\b(?:Basic|Bearer)\s+\S+|(?:sk-|gh[pousr]_|github_pat_)[\w-]+/gi, '[redacted]')
    .replace(/(?:https?|wss?):\/\/[^\s]+/gi, '[url]')
    .slice(0, 4096);
}

// Only scalar metadata crosses this boundary. Never stringify arbitrary rejection
// objects: SDK errors can reference requests, response bodies and credentials.
function safeFields(fields: Record<string, unknown>) {
  const result: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(fields)) {
    if (value instanceof Error) {
      result[key] = redact(value.stack ?? value.message);
    } else if (typeof value === 'string') result[key] = redact(value);
    else if (value === null || typeof value === 'boolean' || typeof value === 'number')
      result[key] = value;
    else if (key === 'error') result[key] = `Non-Error rejection (${typeof value})`;
  }
  return result;
}

function missing(error: unknown) {
  if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
}

export function createLog(directory: string, version: string) {
  const file = join(directory, 'main.log');
  const crash = join(directory, 'crash.json');
  const previous = join(directory, 'crash.previous.json');
  const environment = {
    version,
    platform: process.platform,
    os: release(),
    arch: process.arch,
    electron: process.versions.electron,
  };
  const tail: string[] = [];
  let pending = '';
  let bytes = 0;
  let dropped = 0;
  let writing: Promise<void> | undefined;
  let timer: NodeJS.Timeout | undefined;

  async function append(batch: string, size: number) {
    await mkdir(directory, { recursive: true, mode: 0o700 });
    const current = await stat(file).catch(missing);
    if (current && current.size + size > FILE_BYTES) {
      await rename(`${file}.1`, `${file}.2`).catch(missing);
      await rename(file, `${file}.1`);
    }
    await appendFile(file, batch, { mode: 0o600 });
  }

  async function flush() {
    if (writing) await writing;
    if (!pending || writing) return writing;
    clearTimeout(timer);
    timer = undefined;
    writing = append(pending, bytes)
      .catch(() => {
        // A full disk must not take down Electron or trigger recursive logging.
        dropped++;
      })
      .finally(() => {
        writing = undefined;
      });
    pending = '';
    bytes = 0;
    await writing;
  }

  function log(event: string, fields: Record<string, unknown> = {}) {
    const prefix = event.split('.', 1)[0];
    const component =
      prefix === 'worker'
        ? `worker:${fields.id}`
        : prefix === 'http' || prefix === 'sse'
          ? 'gateway'
          : prefix;
    const level = event.endsWith('.fatal')
      ? 'fatal'
      : /\.(error|failed|gone)$/.test(event) ||
          fields.status === 'error' ||
          Number(fields.status) >= 500
        ? 'error'
        : /\.(slow|lag|unresponsive|peerClosed)$/.test(event) ||
            fields.failed ||
            Number(fields.status) >= 400
          ? 'warn'
          : 'info';
    let line: string;
    try {
      line = JSON.stringify({
        time: new Date().toISOString(),
        level,
        component,
        event,
        processId: process.pid,
        ...(dropped ? { dropped } : {}),
        ...safeFields(fields),
      });
    } catch {
      line = JSON.stringify({
        time: new Date().toISOString(),
        level,
        event,
        error: 'Unreadable error details',
      });
    }
    if (tail.length === TAIL_LINES) tail.shift();
    tail.push(line);
    const size = Buffer.byteLength(line) + 1;
    if (bytes + size > BUFFER_BYTES) {
      dropped++;
      return;
    }
    dropped = 0;
    pending += `${line}\n`;
    bytes += size;
    timer ??= setTimeout(() => void flush(), 250).unref();
  }

  // A fatal exception cannot safely wait for async work. Include even unflushed events.
  function recordCrash() {
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    if (existsSync(crash)) renameSync(crash, previous);
    writeFileSync(
      crash,
      JSON.stringify(
        {
          ...environment,
          ...JSON.parse(tail.at(-1)!),
          recent: tail.slice(0, -1).map((line) => JSON.parse(line)),
        },
        null,
        2,
      ),
      { mode: 0o600 },
    );
  }

  async function diagnostics() {
    const records = await Promise.all(
      [crash, previous].map((path) => readFile(path, 'utf8').catch(missing)),
    );
    return [JSON.stringify(environment), ...tail, ...records.filter(Boolean)].join('\n');
  }
  return { log, flush, recordCrash, diagnostics, directory, environment };
}

export type DesktopLog = ReturnType<typeof createLog>;
