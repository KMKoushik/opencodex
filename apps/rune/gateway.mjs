// Development sidecar. The parent's pipe also closes on a crash or SIGKILL.
import { startGateway } from '../../packages/gateway/src/server.ts';

const gateway = startGateway();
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
