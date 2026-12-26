import assert from 'node:assert/strict';
import test from 'node:test';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import LoginPage from '../../src/components/LoginPage';
import {xiaomiURL} from '../../src/components/XiaomiLogin';

test('网页令牌验证前不展示网关或账号入口，未启用共享服务保留手动登录', () => {
    const render = (needToken: boolean) => renderToStaticMarkup(React.createElement(LoginPage, {
        needToken, onLoginSuccess: () => undefined,
    }));
    assert.match(render(true), /访问令牌/);
    assert.doesNotMatch(render(true), /极客版登录码|米家 App 扫码|手机验证码登录/);
    assert.match(render(false), /极客版登录码/);
    assert.doesNotMatch(render(false), /手机验证码登录|米家 App 扫码/);
});

test('二维码和手机登录只接受小米账号官方展示地址，完整保留原查询参数', () => {
    for (const url of [
        'https://account.xiaomi.com/longPolling/login?ticket=sample',
        'https://c3.account.xiaomi.com/longPolling/login?x=a%2Bb%2Fc%3D&y=one+two',
        'https://cn-1.c3.account.xiaomi.com/longPolling/login?test=1',
    ]) {
        assert.equal(xiaomiURL(url), url);
    }
});

test('拒绝伪装域名、非展示端点、非 HTTPS、凭据、片段和会被浏览器改写的路径', () => {
    const path = '/longPolling/login?ticket=sample';
    const origin = 'https://account.xiaomi.com';
    for (const prefix of [
        'http://account.xiaomi.com', '//account.xiaomi.com', 'https://notaccount.xiaomi.com',
        'https://account.xiaomi.com.example.org', 'https://account.xiaomi.com@other.test',
        'https://other.test@account.xiaomi.com', 'https://user:pass@account.xiaomi.com',
        'https://@account.xiaomi.com', 'https://account.xiaomi.com:1443', 'https://account.xiaomi.com.',
        'https://.account.xiaomi.com', 'https://foo..account.xiaomi.com', 'https://-abc.account.xiaomi.com',
        'https://%61ccount.xiaomi.com', 'https://account.\nxiaomi.com', 'https://account.xiaomi.com\\',
    ]) assert.equal(xiaomiURL(prefix + path), undefined);
    for (const suffix of [
        '/oauth2/authorize', '/longPolling/loginUrl', '/longPolling/login/', '/longPolling/poll',
        '/longPolling/login#', '/longPolling/login#test', '/longPolling%2Flogin',
        '/discard/../longPolling/login', '/x/%2e%2e/longPolling/login', '/longPolling/LOGIN',
        path + '\r\n', path + '#fragment', path + 'x'.repeat(2048),
    ]) assert.equal(xiaomiURL(origin + suffix), undefined);
    for (const url of [
        undefined, null, [], {}, 'bad url', 'javascript:alert(1)', 'data:text/plain,hello',
    ]) assert.equal(xiaomiURL(url), undefined);
});
