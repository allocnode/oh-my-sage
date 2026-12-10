import assert from 'node:assert/strict';
import test from 'node:test';
import { toggleResultStatus } from '../../src/server/apiErrors';

test('启用/禁用规则的状态码：成功 200，不存在 404，其他失败 500', () => {
    assert.equal(toggleResultStatus({ success: true }), 200);
    assert.equal(toggleResultStatus({ success: false, error: '规则 123 不存在' }), 404);
    assert.equal(toggleResultStatus({ success: false, error: '切换规则状态失败: Error: timeout' }), 500);
    assert.equal(toggleResultStatus({ success: false }), 500);
});
