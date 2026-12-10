import assert from 'node:assert/strict';
import test from 'node:test';
import { checkApiRequest, hostnameOf, isHostAllowed, parseAllowedHosts, safeEqual, type GuardRequest } from '../../src/server/security/requestGuard';

function request(overrides: Partial<GuardRequest> = {}): GuardRequest {
    return {
        method: 'GET',
        pathname: '/api/chat',
        host: 'localhost:3000',
        origin: null,
        contentType: null,
        hasBody: false,
        authorization: null,
        cookieToken: null,
        ...overrides,
    };
}

const open = { allowedHosts: [] };

test('Host：回环地址放行，其他主机名必须在允许列表中', () => {
    for (const host of ['localhost:3000', '127.0.0.1:3000', '[::1]:3000', 'LOCALHOST', '127.0.0.1']) {
        assert.equal(checkApiRequest(request({ host }), open).ok, true, host);
    }
    for (const host of ['evil.example:3000', '192.168.1.10:3000', '127.0.0.1.evil.example', null]) {
        const decision = checkApiRequest(request({ host }), open);
        assert.equal(decision.ok, false, String(host));
        if (!decision.ok) assert.equal(decision.status, 403);
    }
    const allowed = parseAllowedHosts(' 192.168.1.10 , Sage.Lan:8080 ,,');
    assert.deepEqual(allowed, ['192.168.1.10', 'sage.lan:8080']);
    assert.equal(isHostAllowed('192.168.1.10:3000', allowed), true);
    assert.equal(isHostAllowed('sage.lan:8080', allowed), true);
    assert.equal(isHostAllowed('sage.lan:3000', allowed), false);
    assert.equal(hostnameOf('[::1]:3000'), '[::1]');
});

test('Origin：存在时 host 必须与请求 Host 一致', () => {
    assert.equal(checkApiRequest(request({ origin: 'http://localhost:3000' }), open).ok, true);
    for (const origin of ['http://evil.example', 'http://localhost:4000', 'null', 'not a url']) {
        const decision = checkApiRequest(request({ origin }), open);
        assert.equal(decision.ok, false, origin);
        if (!decision.ok) assert.equal(decision.status, 403);
    }
});

test('Content-Type：写请求必须是 JSON；不带请求体的 DELETE 可省略', () => {
    for (const method of ['POST', 'PUT', 'PATCH']) {
        assert.equal(checkApiRequest(request({ method, contentType: 'application/json; charset=utf-8', hasBody: true }), open).ok, true, method);
        assert.equal(checkApiRequest(request({ method, contentType: 'text/plain', hasBody: true }), open).ok, false, method);
        assert.equal(checkApiRequest(request({ method, contentType: null, hasBody: false }), open).ok, false, method);
    }
    assert.equal(checkApiRequest(request({ method: 'DELETE' }), open).ok, true);
    assert.equal(checkApiRequest(request({ method: 'DELETE', contentType: 'text/plain', hasBody: true }), open).ok, false);
    assert.equal(checkApiRequest(request({ method: 'HEAD' }), open).ok, true);
});

test('访问令牌：设置后要求 Bearer 或 Cookie，登录接口除外；未设置时不检查', () => {
    const config = { allowedHosts: [], authToken: 's3cret' };
    const denied = checkApiRequest(request(), config);
    assert.deepEqual(denied, { ok: false, status: 401, error: '需要访问令牌', authRequired: true });
    assert.equal(checkApiRequest(request({ authorization: 'Bearer s3cret' }), config).ok, true);
    assert.equal(checkApiRequest(request({ authorization: 'bearer  s3cret ' }), config).ok, true);
    assert.equal(checkApiRequest(request({ authorization: 'Bearer wrong' }), config).ok, false);
    assert.equal(checkApiRequest(request({ cookieToken: 's3cret' }), config).ok, true);
    assert.equal(checkApiRequest(request({ cookieToken: 's3cre' }), config).ok, false);
    assert.equal(checkApiRequest(request({ pathname: '/api/web-auth' }), config).ok, true);
    // 登录接口仍做 Host 校验
    assert.equal(checkApiRequest(request({ pathname: '/api/web-auth', host: 'evil.example' }), config).ok, false);
    assert.equal(checkApiRequest(request(), { allowedHosts: [], authToken: '' }).ok, true);
});

test('safeEqual 比较内容和长度', () => {
    assert.equal(safeEqual('abc', 'abc'), true);
    assert.equal(safeEqual('abc', 'abd'), false);
    assert.equal(safeEqual('abc', 'abcd'), false);
    assert.equal(safeEqual('', ''), true);
});
