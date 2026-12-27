import assert from 'node:assert/strict';
import { mkdtemp, readFile, symlink, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

test('pull rejects unsafe IDs, mismatched replies and overwrites of edited rules', async t => {
    const {pull} = await import(pathToFileURL(join(process.cwd(), 'scripts/rules.mjs')).href);
    const dir = await mkdtemp(join(tmpdir(), 'sage rules '));
    t.after(() => rm(dir, {recursive:true,force:true}));
    const data = {id:'rule_A-1', hash:'0123456789abcdef', layoutHash:'123456789abcdef0', name:'A\n# id: other',
        enable:false, nodeCount:1, text:'a load'};
    const client = (reply:object) => ({ async callTool() { return {structuredContent:reply}; } });
    for(const id of ['../other','/absolute','..\\dest','C:\\file','a\nb','undefined','CON','',1]) {
        await assert.rejects(pull(client({graphs:[{id}]}), [], dir), /规则文件 ID|rule file ID/);
        await assert.rejects(pull(client(data), [id], dir), /规则文件 ID|rule file ID/);
    }
    const file = join(dir, data.id+'.rule');
    const fetch = (reply:object) => pull(client(reply), [data.id], dir);
    await assert.rejects(fetch({...data,id:'other'}));
    await assert.rejects(fetch({...data,truncated:true}));
    await fetch(data);
    const text = await readFile(file,'utf8');
    assert.ok(text.includes('# layout: '+data.layoutHash));
    assert.ok(!text.includes('\n# id: other'));
    await writeFile(file,text+'local edit\n');
    await assert.rejects(fetch(data));
    assert.equal(await readFile(file,'utf8'),text+'local edit\n');
    if(process.platform!=='win32'){
        await symlink(file,join(dir,'alias.rule'));
        await assert.rejects(pull(client({...data,id:'alias'}), ['alias'], dir), /普通文件|regular rule file/);
    }
});
