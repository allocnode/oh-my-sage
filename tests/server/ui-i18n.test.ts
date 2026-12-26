import assert from 'node:assert/strict';
import {test} from 'node:test';
import React, {createElement as h} from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import Chat from '../../src/components/Chat';
import DevicePanel from '../../src/components/DevicePanel';
import GraphPanel from '../../src/components/GraphPanel';
import LoginPage from '../../src/components/LoginPage';
import Markdown from '../../src/components/Markdown';
import SessionPanel from '../../src/components/SessionPanel';
import {resolveLocale} from '../../src/i18n/locale';
import {UiLocale} from '../../src/i18n/ui';
import {uiMessages} from '../../src/i18n/ui-messages';

const noop = () => {};
function render(preference: string | null, node: React.ReactNode): string {
    return renderToStaticMarkup(h(UiLocale.Provider, {value: resolveLocale(preference)}, node));
}

test('Web locale is request-scoped and Chinese is the default when no language is sent', () => {
    const page = h(LoginPage, {onLoginSuccess: noop});
    assert.match(render(null, page), /极客版登录码/);
    const en = render('en-GB,zh;q=0.7', page);
    assert.match(en, /6-digit hub code/);
    assert.match(en, /aria-label="Geek Mode code"/);
    assert.doesNotMatch(en, /\p{Script=Han}/u);
    assert.match(render('zh-CN', page), /极客版登录码/);
    assert.match(render('en', h(LoginPage, {needToken: true, onLoginSuccess: noop})), /Verify token/);
    assert.equal(uiMessages.en.lang, 'en');
    assert.equal(uiMessages.zh.lang, 'zh-CN');
    assert.deepEqual(Object.keys(uiMessages.en).sort(), Object.keys(uiMessages.zh).sort());
});

test('English chat controls and Markdown image labels preserve authored text', () => {
    const chat = render('en', h(Chat, {}));
    assert.match(chat, /Check device status/);
    assert.match(chat, /Create an automation/);
    assert.match(chat, /Shift\+Enter/);
    assert.doesNotMatch(chat, /\p{Script=Han}/u);
    const image = render('en', h(Markdown, {content: '![卧室](https://example.org/light)'}));
    assert.match(image, /\[Image\] 卧室/);
    assert.doesNotMatch(image, /<img/);
});

test('Room, device, rule and conversation names are never translated as UI labels', () => {
    const devices = render('en', h(DevicePanel, {
        devices: [{name: '会话', roomName: '规则', did: 'fixture', model: 'fixture.lamp', online: true}],
    }));
    assert.match(devices, /Search devices/);
    assert.match(devices, /规则/);
    assert.match(devices, /会话/);
    const graphs = render('en', h(GraphPanel, {
        graphs: [{id: 'fixture', name: '设备', enable: true, lastUpdateTime: Date.now() - 65_000}],
        onDelete: noop, onToggle: noop, onRefresh: noop,
    }));
    assert.match(graphs, /Toggle rule “设备”/);
    assert.match(graphs, /1 minute ago/);
    assert.equal(uiMessages.en.hoursAgo(2), '2 hours ago');
    const now = new Date().toISOString();
    const chats = render('en', h(SessionPanel, {
        sessions: [{id: 'fixture', title: '发送', summary: '启用', createdAt: now,
            updatedAt: now, isActive: false, messageCount: 1}],
        onNewSession: noop, onSelectSession: noop, onDeleteSession: noop, onRefresh: noop,
    }));
    assert.match(chats, /Delete chat “发送”/);
    assert.match(chats, /启用/);
    assert.match(chats, /1 message</);
    assert.equal(uiMessages.en.messageCount(2), '2 messages');
    assert.equal(uiMessages.zh.messageCount(2), '2 条');
});
