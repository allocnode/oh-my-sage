import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import test from 'node:test';
import { AESGCMCipher } from '../../src/core/gateway/client';

test('认证失败的帧不推进解密计数器，后续合法帧仍可解密', () => {
    const key = crypto.randomBytes(16);
    const nonce = crypto.randomBytes(8);
    const sender = new AESGCMCipher(key, nonce);
    const receiver = new AESGCMCipher(key, nonce);
    const first = sender.encrypt(Buffer.from('a'));
    const second = sender.encrypt(Buffer.from('b'));

    // 伪造计数器很大的帧：认证失败
    const forged = Buffer.from(second);
    forged.writeUInt32LE(1000, 0);
    assert.throws(() => receiver.decrypt(forged));

    assert.equal(receiver.decrypt(first).toString(), 'a');
    assert.equal(receiver.decrypt(second).toString(), 'b');
    assert.throws(() => receiver.decrypt(first), /Replay attack/);
});
