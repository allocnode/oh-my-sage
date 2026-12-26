// Run separately for each compiled TS server. All inputs are synthetic.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { performance } from 'node:perf_hooks';

const fromBuild = createRequire(resolve(process.argv[2] || 'dist/mcp', 'mcp/server.js'));
const { getDevice } = fromBuild('../core/tools/device.js');
const { validateGraphCapabilitiesWithGateway } = fromBuild('../core/tools/capabilityValidation.js');
const { summarizeDevice } = fromBuild('./utils.js');
const dids = Array.from({ length: 100 }, (_, i) => 'lamp' + i);
const urn = 'urn:miot-spec-v2:device:light:0000A001:example-lamp:1';
const devList = Object.fromEntries(dids.map(did => [did, {
  did, name: did, model: 'example.lamp', urn, online: true, specV2Access: true, pushAvailable: true,
}]));
const services = Array.from({ length: 4 }, (_, i) => ({
  iid: i + 2, description: 'Channel ' + i,
  properties: Array.from({ length: 4 }, (_, j) => ({
    iid: j + 1, format: 'uint8', description: 'Level ' + j,
    access: ['read', 'write', 'notify'], 'value-range': [0, 100, 1], unit: 'percentage',
  })),
}));
const graph = { id: 'fixture', nodes: Array.from({ length: 500 }, (_, i) => ({
  id: 'out' + i, type: 'deviceOutput', cfg: { urn },
  props: { did: dids[i % dids.length], siid: 2 + i % 4, piid: 1 + Math.floor(i / 4) % 4, value: i % 101 },
})) };
let lists = 0, specs = 0, missing = 0;
globalThis.fetch = async () => {
  specs++;
  return Response.json({ services });
};
const fixture = count => ({ async callApi(method) {
  assert.equal(method, 'getDevList');
  count();
  return { devList };
} });
const peer = fixture(() => lists++);
const lookup = async () => {
  const result = await getDevice(peer, dids);
  assert.equal(result.data.length, dids.length);
  assert.equal(result.data[0].properties.length, 16);
  return result.data;
};
const check = async () => {
  const report = await validateGraphCapabilitiesWithGateway(peer, graph, { skipVariables: true });
  assert.deepEqual(report.errors, []);
  assert.equal(report.valid, true);
};
const sample = async run => {
  const times = [];
  for (let i = 0; i < 55; i++) {
    const start = performance.now();
    await run();
    if (i >= 5) times.push(performance.now() - start);
  }
  times.sort((a, b) => a - b);
  return { p50: +times[24].toFixed(3), p95: +times[47].toFixed(3) };
};
const batch = await lookup();
const bytes = Buffer.byteLength(JSON.stringify(summarizeDevice(batch[0])));
const lookupMs = await sample(lookup);
const validationMs = await sample(check);
await getDevice(fixture(() => missing++), ['missing']);
assert.equal(lists, 1);
assert.equal(specs, 1);
console.log(JSON.stringify({ lookupMs, validationMs, maxRssKiB: process.resourceUsage().maxRSS,
  bytes, lists, specs, missing }));
