// Development sidecar. The parent's pipe also closes on a crash or SIGKILL.
import { startGateway } from '../../packages/gateway/src/server.ts';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

// Only the packaged sidecar has a web client for paired browsers.
const assets = join(import.meta.dirname, 'remote-web');
const gateway = startGateway(existsSync(join(assets, 'index.html')) ? { assets } : {});
let closing = false;
async function close() {
  if (closing) return;
  closing = true;
  await (await gateway).close();
  process.exit(0);
}
process.stdin.on('end', close).resume();
process.once('SIGTERM', close);
process.once('SIGINT', close);
const { url } = await gateway;
if (!closing) console.log(url);
