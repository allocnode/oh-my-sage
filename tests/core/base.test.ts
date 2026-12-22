import assert from 'node:assert/strict';
import test from 'node:test';
import type { Graph, GraphNode } from '../../src/core/types/graph';
import { layoutNodes, validateGraph } from '../../src/core/tools/base';

function node(
    id: string,
    type: string,
    inputs: Record<string, unknown>,
    outputs: Record<string, string[]>,
    props: Record<string, unknown> = {}
): GraphNode {
    return { id, type, cfg: { name: type, version: 1 }, props, inputs, outputs };
}

function graph(nodes: GraphNode[]): Graph {
    return {
        id: 'testgraph',
        nodes,
        cfg: {
            id: 'testgraph',
            enable: false,
            uiType: 'graph',
            userData: {
                name: 'validator test',
                lastUpdateTime: 0,
                transform: { x: 0, y: 0, scale: 1, rotate: 0 },
            },
        },
    };
}

function conditionGraph(logic: GraphNode, targetPort: string): Graph {
    return graph([
        node('load', 'onLoad', {}, { output: ['cond.trigger'] }),
        node('range', 'timeRange', {}, { output: [`logic.${targetPort}`] }),
        logic,
        node('cond', 'condition', { trigger: null, condition: null }, { met: [], unmet: [] }),
    ]);
}

test('timeRange 可以连接 logicOr、logicAnd 和 logicNot 的条件输入', () => {
    const cases = [
        conditionGraph(node('logic', 'logicOr', { input0: null }, { output: ['cond.condition'] }), 'input0'),
        conditionGraph(node('logic', 'logicAnd', { input0: null, input1: null }, { output: ['cond.condition'] }), 'input1'),
        conditionGraph(node('logic', 'logicNot', { input: null }, { output: ['cond.condition'] }), 'input'),
    ];

    for (const value of cases) {
        assert.equal(validateGraph(value).some((error) => error.type === 'tr_wrong_target'), false);
    }
});

test('timeRange 经 logicAnd/logicNot 到达 deviceOutput.trigger 时不报错', () => {
    const directAnd = graph([
        node('range', 'timeRange', {}, { output: ['and1.input0'] }),
        node('sensor', 'deviceInput', {}, { output: ['and1.input1'] }),
        node('and1', 'logicAnd', { input0: null, input1: null }, { output: ['act.trigger'] }),
        node('act', 'deviceOutput', { trigger: null }, { output: [] }),
    ]);
    const notThenAnd = graph([
        node('range', 'timeRange', {}, { output: ['not1.input'] }),
        node('not1', 'logicNot', { input: null }, { output: ['and1.input0'] }),
        node('sensor', 'deviceInput', {}, { output: ['and1.input1'] }),
        node('and1', 'logicAnd', { input0: null, input1: null }, { output: ['act.trigger'] }),
        node('act', 'deviceOutput', { trigger: null }, { output: [] }),
    ]);

    assert.equal(validateGraph(directAnd).some((error) => error.type === 'tr_wrong_target'), false);
    assert.equal(validateGraph(notThenAnd).some((error) => error.type === 'tr_wrong_target'), false);

    // timeRange 直连 deviceOutput.trigger 仍应报错
    const directToAction = graph([
        node('range', 'timeRange', {}, { output: ['act.trigger'] }),
        node('act', 'deviceOutput', { trigger: null }, { output: [] }),
    ]);
    assert.equal(validateGraph(directToAction).some((error) => error.type === 'tr_wrong_target' && error.level === 'error'), true);
});

test('timeRange 连接事件端口仍然报错', () => {
    const value = graph([
        node('range', 'timeRange', {}, { output: ['cond.trigger'] }),
        node('cond', 'condition', { trigger: null, condition: null }, { met: [], unmet: [] }),
    ]);

    assert.equal(validateGraph(value).some((error) => error.type === 'tr_wrong_target' && error.level === 'error'), true);
});

test('timeRange 连接未声明的 logic 端口仍然报错', () => {
    const value = conditionGraph(
        node('logic', 'logicOr', { input0: null }, { output: ['cond.condition'] }),
        'input999'
    );

    assert.equal(validateGraph(value).some((error) => error.type === 'tr_wrong_target' && error.level === 'error'), true);
});

test('logic 条件链未到达 condition.condition 时仍然报错', () => {
    const value = graph([
        node('range', 'timeRange', {}, { output: ['logic.input0'] }),
        node('logic', 'logicOr', { input0: null }, { output: ['set.input'] }),
        node('set', 'varSetNumber', { input: null }, { output: [] }),
    ]);

    assert.equal(validateGraph(value).some((error) => error.type === 'tr_wrong_target' && error.level === 'error'), true);
});

test('condition 缺少 condition 来源仍然报错', () => {
    const value = graph([
        node('load', 'onLoad', {}, { output: ['cond.trigger'] }),
        node('cond', 'condition', { trigger: null, condition: null }, { met: [], unmet: [] }),
    ]);

    assert.equal(validateGraph(value).some((error) => error.type === 'cond_no_condition' && error.level === 'error'), true);
});

test('output2 连接 state 节点仍然报错，连接 event 输入不报该错误', () => {
    const invalid = graph([
        node('get', 'varGet', { input: null }, { output: [], output2: ['range.trigger'] }),
        node('range', 'timeRange', {}, { output: [] }),
    ]);
    const valid = graph([
        node('get', 'varGet', { input: null }, { output: [], output2: ['set.input'] }),
        node('set', 'varSetNumber', { input: null }, { output: [] }),
    ]);

    assert.equal(validateGraph(invalid).some((error) => error.type === 'output2_to_state' && error.level === 'error'), true);
    assert.equal(validateGraph(valid).some((error) => error.type === 'output2_to_state'), false);
});

test('deviceGetSetVar 接受极客版 UI 生成的单 output 结构', () => {
    const value = graph([
        node('queryvar', 'deviceGetSetVar', { input: null }, { output: [] }, {
            did: 'device', siid: 2, piid: 1, dtype: 'number', id: 'value1', scope: 'global',
        }),
    ]);

    assert.deepEqual(validateGraph(value), []);
});

function noteNode(
    id: string,
    text: string,
    inputs: Record<string, unknown> = {},
    outputs: Record<string, string[]> = { output: [] }
): GraphNode {
    return {
        id,
        type: 'nop',
        cfg: { name: 'nop', version: 1, background: '#80CAFF', contents: [{ insert: text }] },
        props: {},
        inputs,
        outputs,
    };
}

test('合法的 nop 备注节点不产生任何错误', () => {
    const value = graph([
        noteNode('note1', '用途   有人进入时自动开灯\n'),
        node('load', 'onLoad', {}, { output: ['set.input'] }),
        node('set', 'varSetNumber', { input: null }, { output: [] }),
    ]);

    assert.deepEqual(validateGraph(value), []);
});

test('nop 节点声明 inputs 报错', () => {
    const value = graph([noteNode('note1', '备注', { trigger: null })]);

    assert.equal(validateGraph(value).some((error) => error.type === 'nop_has_inputs' && error.level === 'error'), true);
});

test('nop 节点连接下游节点报错', () => {
    const value = graph([
        noteNode('note1', '备注', {}, { output: ['set.input'] }),
        node('set', 'varSetNumber', { input: null }, { output: [] }),
    ]);

    assert.equal(validateGraph(value).some((error) => error.type === 'nop_has_outputs' && error.level === 'error'), true);
});

test('其他节点连接到 nop 报错', () => {
    const value = graph([
        node('load', 'onLoad', {}, { output: ['note1.input'] }),
        noteNode('note1', '备注', { input: null }),
    ]);

    assert.equal(validateGraph(value).some((error) => error.type === 'nop_has_incoming' && error.level === 'error'), true);
});

test('nop 备注正文为空只给出 warn，不阻止写入', () => {
    const errors = validateGraph(graph([noteNode('note1', '   \n')]));

    assert.equal(errors.some((error) => error.type === 'nop_empty' && error.level === 'warn'), true);
    assert.equal(errors.some((error) => error.level === 'error'), false);
});

test('validateGraph 报告重复 ID 与缺失的 props/inputs/outputs', () => {
    const missing = { id: 'bare', type: 'delay', cfg: { name: 'delay', version: 1 } } as unknown as GraphNode;
    const errors = validateGraph(graph([
        node('dup', 'onLoad', {}, { output: [] }),
        node('dup', 'onLoad', {}, { output: [] }),
        missing,
    ]));
    const types = errors.filter((error) => error.level === 'error').map((error) => `${error.nodeId}:${error.type}`);
    for (const expected of ['dup:duplicate_id', 'bare:missing_props', 'bare:missing_inputs', 'bare:missing_outputs']) {
        assert.ok(types.includes(expected), `${expected} 不在 ${types.join(', ')}`);
    }
});

test('validateGraph 要求 deviceGet/varGet 声明 output2', () => {
    const errors = validateGraph(graph([node('get', 'deviceGet', { input: null }, { output: [] })]));
    assert.ok(errors.some((error) => error.type === 'missing_output2' && error.level === 'error'));
});

test('validateGraph 拒绝连到任何无输入节点（含 deviceInput）', () => {
    for (const type of ['timeRange', 'alarmClock', 'onLoad', 'varChange', 'deviceInputSetVar', 'deviceInput']) {
        const errors = validateGraph(graph([
            node('load', 'onLoad', {}, { output: ['src.input'] }),
            node('src', type, {}, { output: [] }),
        ]));
        assert.ok(errors.some((error) => error.type === 'state_has_incoming' && error.level === 'error' && error.nodeId === 'src'), type);
    }
});

test('validateGraph 拒绝连到目标未声明的输入端口，logicOr/signalOr 按已声明的 inputN 判断', () => {
    const errors = validateGraph(graph([
        node('load', 'onLoad', {}, { output: ['wait.trigger', 'or1.input1', 'or1.input2'] }),
        node('wait', 'delay', { input: null }, { output: [] }, { timeout: 1000 }),
        node('or1', 'signalOr', { input0: null, input1: null }, { output: [] }),
    ]));
    const undeclared = errors.filter((error) => error.type === 'undeclared_input');
    assert.deepEqual(undeclared.map((error) => error.nodeId).sort(), ['or1', 'wait']);
    assert.ok(undeclared.every((error) => error.level === 'error'));
    assert.ok(undeclared.some((error) => error.message.includes('"input2"')));
});

test('一个输入端口接多条线只给 warn，不阻止写入', () => {
    const errors = validateGraph(graph([
        node('a', 'onLoad', {}, { output: ['set.input'] }),
        node('b', 'varChange', {}, { output: ['set.input'] }, { id: 'x', scope: 'global', operator: '=', v1: 1 }),
        node('set', 'varSetNumber', { input: null }, { output: [] }),
    ]));
    assert.equal(errors.some((error) => error.level === 'error'), false);
    const warn = errors.find((error) => error.type === 'multiple_incoming');
    assert.equal(warn?.level, 'warn');
    assert.match(warn!.message, /signalOr/);
});

test('事件输出接进 statusLast.input 只给 warn；状态输出不报', () => {
    const eventFed = validateGraph(graph([
        node('load', 'onLoad', {}, { output: ['wait.input'] }),
        node('wait', 'delay', { input: null }, { output: ['last.input'] }, { timeout: 1000 }),
        node('last', 'statusLast', { input: null }, { output: [] }, { timeout: 5000 }),
    ]));
    assert.equal(eventFed.some((error) => error.level === 'error'), false);
    assert.ok(eventFed.some((error) => error.type === 'event_to_status_last' && error.level === 'warn'));

    const stateFed = validateGraph(graph([
        node('motion', 'deviceInput', {}, { output: ['last.input'] }, { did: 'd', siid: 2, piid: 1, operator: '=', v1: true }),
        node('last', 'statusLast', { input: null }, { output: [] }, { timeout: 5000 }),
    ]));
    assert.equal(stateFed.some((error) => error.type === 'event_to_status_last'), false);
});

test('节点 ID 含下划线只给 warn，其他非法字符报错', () => {
    const errors = validateGraph(graph([node('a_b', 'onLoad', {}, { output: [] }), node('a-b', 'onLoad', {}, { output: [] })]));
    assert.equal(errors.find((error) => error.nodeId === 'a_b')?.level, 'warn');
    assert.equal(errors.find((error) => error.nodeId === 'a-b')?.level, 'error');
});

test('annotation text supports legacy strings and ignores non-text inserts', () => {
    const note = noteNode('note', '');
    note.cfg.contents = 'Legacy note';
    assert.deepEqual(validateGraph(graph([note])), []);
    note.cfg.contents = [null, { insert: { image: 'example' } }, { insert: 'Rich text' }];
    assert.deepEqual(validateGraph(graph([note])), []);
});

test('annotations do not move flow nodes and receive separate positions', () => {
    const flow = [node('load', 'onLoad', {}, { output: ['set.input'] }), node('set', 'varSetNumber', { input: null }, { output: [] })];
    const annotated = structuredClone(flow);
    const first = noteNode('first', 'First');
    const second = noteNode('second', 'Second');
    layoutNodes(flow);
    layoutNodes([first, ...annotated, second]);
    assert.deepEqual(annotated, flow);
    const firstPos = first.cfg.pos as { y: number; height: number };
    const secondPos = second.cfg.pos as { y: number; height: number };
    const flowPos = flow[0].cfg.pos as { y: number };
    assert.ok(firstPos.y + firstPos.height < flowPos.y);
    assert.ok(secondPos.y + secondPos.height < firstPos.y);
});

test('annotation-only layout preserves existing size and rich-text content', () => {
    const existing = noteNode('existing', 'Keep this');
    existing.cfg.pos = { x: -100, y: -900, width: 700, height: 600 };
    const original = structuredClone(existing);
    const added = noteNode('added', 'New');
    layoutNodes([existing, added]);
    assert.deepEqual(existing, original);
    const addedPos = added.cfg.pos as { y: number; height: number };
    assert.ok(addedPos.y + addedPos.height < -900);
});
