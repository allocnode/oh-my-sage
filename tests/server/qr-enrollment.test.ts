import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, readFile, rm, stat, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {challenge, Enrollment, lifetime, type Read, stageGrant, waitForConsent} from '../../src/server/account/qr';

const prompt = {qs:'fixture',_sign:'fixture',code:70016};
const qr = {code:0,loginUrl:'https://a.account.xiaomi.com/longPolling/login?ticket=fixture',lp:'https://a.lp.account.xiaomi.com/poll'};
const authorized = {code:0, userId:12345,passToken:'test-only',unused:'no'};
function deferred() {
    let resolve!: (data: Record<string,unknown>)=>void;
    const promise = new Promise<Record<string,unknown>>(yes => {resolve=yes});
    return {promise,resolve};
}
const flush = () => new Promise(resolve => setImmediate(resolve));
function transport(consent: Promise<Record<string,unknown>>): Read {
    return async url => {
        if(url.pathname==='/pass/serviceLogin') return prompt;
        if(url.pathname==='/longPolling/loginUrl') {
            assert.equal(url.searchParams.get('sid'),'mijia');
            return qr;
        }
        assert.equal(url.href,qr.lp);
        return consent;
    };
}

test('Only the requesting browser sees its code. A grant alone is not a hub connection', async () => {
    const saved: unknown[]=[];
    const result=deferred();
    const e=new Enrollment(transport(result.promise),async (_,data)=>{saved.push(data)});
    assert.deepEqual(await e.begin('first','test'), {status:'pending',qr:qr.loginUrl});
    assert.deepEqual(e.view('other'),{status:'idle'});
    e.cancel('other');
    await assert.rejects(e.begin('other','test'));
    assert.equal(saved.length,0);
    result.resolve(authorized);
    await flush();
    assert.deepEqual(e.view('first'),{status:'connecting'});
    assert.deepEqual(saved,[{account:'12345',pass_token:'test-only'}]);
});

test('Cancellation or expiry discards a late QR approval', async () => {
    for (const mode of ['cancel','expire']) {
        let now=0, count=0;
        const result=deferred();
        const e=new Enrollment(transport(result.promise),async()=>{count++},()=>now);
        await e.begin('browser','unused');
        if(mode==='cancel') e.cancel('browser');
        else now=lifetime+1;
        result.resolve(authorized);
        await flush();
        assert.equal(count,0);
        assert.equal(e.view('browser').status,mode==='cancel'?'idle':'expired');
    }
});

test('Untrusted QR URLs and malformed or rejected consent never reach enrollment', async () => {
    const signal=new AbortController().signal;
    for(const value of ['http://account.xiaomi.com','https://account.xiaomi.com.invalid','https://localhost','https://x@account.xiaomi.com','https://account.xiaomi.com:8443']) {
        for(const field of ['loginUrl','lp']) {
            await assert.rejects(challenge(signal,async url => url.pathname.startsWith('/pass')?prompt:{...qr,[field]:value}));
        }
    }
    for(const data of [{...authorized,code:1},{...authorized,passToken:'a;b'}, {...authorized,userId:'not-an-id'}]) {
        const read=transport(Promise.resolve(data));
        await assert.rejects(waitForConsent(await challenge(signal,read),signal,read));
    }
});

test('Grant staging preserves the working grant until verified by Rust', async()=>{
    const dir=await mkdtemp(join(tmpdir(),'sage-test-'));
    try {
        const path=join(dir,'grant');
        await writeFile(path,'original',{mode:0o600});
        await stageGrant(path,{account:'12345',pass_token:'fixture'},new AbortController().signal);
        assert.equal(await readFile(path,'utf8'),'original');
        if(process.platform!=='win32') assert.equal((await stat(path+'.pending')).mode & 0o777,0o600);
        assert.equal(JSON.parse(await readFile(path+'.pending','utf8')).account,'12345');
    } finally {await rm(dir,{recursive:true,force:true});}
});

test('A slow hub connection after consent is not an expired QR code', async () => {
    let now = 0;
    const e = new Enrollment(transport(Promise.resolve(authorized)), async () => {}, () => now);
    await e.begin('browser', 'unused');
    await flush();
    assert.equal(e.view('browser').status, 'connecting');
    now += 61000;
    assert.equal(e.view('browser').status, 'failed');
    assert.equal(e.view('browser').status, 'failed');
});
