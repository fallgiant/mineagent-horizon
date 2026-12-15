// Run with node tools/parity/discovery.mjs. Compare actual responses, including schemas
// and page boundaries, with the locally archived December 15 adapter.
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { discover } from '../../reference/fleet-20261215/mcp-server/dist/discovery.js';

const base = fileURLToPath(new URL('.', import.meta.url));
const catalog = JSON.parse(readFileSync(join(base, '../../reference/fleet-20261215/mcp-server/tool-catalog.json')));
const requests = [
  {}, { name: 'food.eat' }, { name: 'unknown', search: 'where am I' },
  { search: 'the a an to and for with how do i am my is can please' },
  { search: 'searchnoresults' }, { search: 'mining', offset: 100 },
  { search: 'dig '.repeat(64) + 'bedrock' },
  { search: Array.from({length:32}, (_,i)=>'test'+i).join(' ')+' inventory' },
];
for (let offset=0; offset<catalog.length; offset+=7) requests.push({offset, limit:7, compact:true});
for (const {name} of catalog) {
  const alias = 'mcp__mineagent__'+name.replaceAll('.', '_');
  requests.push({name}, {name:' '+alias.toUpperCase()+' ', compact:true}, {search:alias}, {search:name,limit:3});
}
const terms = new Set([
  'dig', 'dig out a chunk to bedrock', 'builder progress remaining blocks', 'private furnace',
  'stop mining', 'stop following', 'stop eating', 'eat food heal hunger', 'get wood',
  'inspect blocks nearby', 'walk to coordinates', 'who is online', 'where am I',
  'inventory select hotbar use item hold right click', 'check inventory', 'guard player',
  'protect someone from hostile mobs', 'escort companion', 'food', 'compact', 'get',
  'food.eat', 'abort flight', 'cancel', 'halt', 'mobs', 'smelt iron', '📦 inventory'
]);
for (const tool of catalog) {
  for (const w of tool.description.toLowerCase().match(/[a-z0-9]+/g) ?? []) terms.add(w);
}
for (const search of terms) requests.push({search,compact:true});
const tmp = mkdtempSync(join(tmpdir(),'mineagent-discovery-'));
let compared = 0;
try {
  const exe = join(tmp, 'discovery');
  execFileSync('rustc', ['--edition=2024','-A','dead_code','-O',join(base,'discovery.rs'),'-o',exe]);
  for (const [tools, queries] of [[catalog,requests],
      [catalog.filter(t=>t.name.startsWith('baritone.')),requests.slice(0,50)],
      [[],requests.slice(0,8)]]) {
    const input = [tools,...queries].map(x=>JSON.stringify(x)).join('\n')+'\n';
    const actual = execFileSync(exe, [], {input,encoding:'utf8',maxBuffer:32*1024*1024}).trimEnd().split('\n');
    assert.equal(actual.length,queries.length);
    for (const [i, args] of queries.entries()) {
      const expected = discover(tools,args.search,args.name,args);
      assert.deepEqual(JSON.parse(actual[i]),expected,JSON.stringify(args));
      compared++;
    }
  }
  console.log(compared, 'Rust discovery responses matched the December 15 adapter');
} finally {
  rmSync(tmp,{recursive:true,force:true});
}
