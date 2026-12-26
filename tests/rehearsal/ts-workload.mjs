// Load a compiled copy of the selected TS baseline with only a synthetic peer.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const [compiled, file] = process.argv.slice(2);
assert.ok(process.env.OH_MY_SAGE_STATE_DIR && file && compiled);
const fromBuild = createRequire(resolve(compiled, 'mcp/server.js'));
const { createServer } = fromBuild('./server.js');
const { StdioServerTransport } = fromBuild('@modelcontextprotocol/sdk/server/stdio.js');
const graphs = new Map(JSON.parse(readFileSync(file, 'utf8')).map(g => [g.id, g]));
let variables = [];
const gateway = {
  isConnected: () => true,
  async callApi(method, args = {}) {
    switch (method) {
      case 'getDevList': return { devList: {} };
      case 'getGraphList': return structuredClone(Array.from(graphs.values(), g => g.cfg));
      case 'getGraph': return { id: args.id, nodes: structuredClone(graphs.get(args.id).nodes) };
      case 'getVarScopeList': return [...new Set(['global', ...variables.map(v => v.scope)])];
      case 'getVarList': return structuredClone(variables.filter(v => v.scope === args.scope));
      case 'setGraph': graphs.set(args.id, structuredClone(args)); return;
      case 'deleteGraph': graphs.delete(args.id); return;
      case 'createVar': variables.push(structuredClone(args)); return;
      case 'deleteVar':
        variables = variables.filter(v => v.scope !== args.scope || (!args.all && v.id !== args.id));
        return;
      default: throw new Error('Unexpected fixture method: ' + method);
    }
  },
};
const manager = { gateway, isConnected: () => true, ensureConnected() {} };
const server = createServer({}, manager);
await server.connect(new StdioServerTransport());
process.stdin.on('end', () => {
  assert.equal(graphs.size, 39);
  assert.equal(variables.length, 0);
});
