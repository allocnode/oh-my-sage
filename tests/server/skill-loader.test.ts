import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {clearSkillsCache, frontmatterField, listResources, loadSkills, readSkillFile} from '../../src/server/skills/loader';

test('Skill 资源列表递归发现嵌套参考文件', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-skill-'));
    try {
        fs.mkdirSync(path.join(root, 'references', 'patterns'), {recursive: true});
        fs.writeFileSync(path.join(root, 'SKILL.md'), 'ignored');
        fs.writeFileSync(path.join(root, 'references', 'index.md'), 'index');
        fs.writeFileSync(path.join(root, 'references', 'patterns', 'sync.md'), 'sync');

        assert.deepEqual(listResources(root).sort(), [
            'references/index.md',
            'references/patterns/sync.md',
        ]);
    } finally {
        fs.rmSync(root, {recursive: true, force: true});
    }
});

test('Skill 资源列表忽略隐藏目录并保持稳定顺序', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-skill-'));
    try {
        fs.mkdirSync(path.join(root, 'references'), {recursive: true});
        fs.mkdirSync(path.join(root, '.private'), {recursive: true});
        fs.writeFileSync(path.join(root, 'z.md'), 'z');
        fs.writeFileSync(path.join(root, 'references', 'b.md'), 'b');
        fs.writeFileSync(path.join(root, 'references', 'a.md'), 'a');
        fs.writeFileSync(path.join(root, '.private', 'secret.md'), 'secret');

        assert.deepEqual(listResources(root), [
            'references/a.md',
            'references/b.md',
            'z.md',
        ]);
    } finally {
        fs.rmSync(root, {recursive: true, force: true});
    }
});

test('Skill 文件读取拒绝同前缀兄弟目录越界', () => {
    const root = fs.mkdtempSync(path.join(process.cwd(), '.agents', 'skills', 'loader-test-'));
    const sibling = `${root}-private`;
    try {
        fs.mkdirSync(sibling);
        fs.writeFileSync(path.join(root, 'SKILL.md'), [
            '---',
            'name: loader-test',
            'description: loader test',
            '---',
            'test',
        ].join('\n'));
        fs.writeFileSync(path.join(sibling, 'secret.md'), 'secret');

        clearSkillsCache();
        assert.equal(readSkillFile('loader-test', `../${path.basename(sibling)}/secret.md`), null);
    } finally {
        clearSkillsCache();
        fs.rmSync(root, {recursive: true, force: true});
        fs.rmSync(sibling, {recursive: true, force: true});
    }
});

test('Skill 文件读取拒绝符号链接越界', {skip: process.platform === 'win32'}, () => {
    const root = fs.mkdtempSync(path.join(process.cwd(), '.agents', 'skills', 'loader-link-test-'));
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-outside-'));
    try {
        fs.writeFileSync(path.join(root, 'SKILL.md'), [
            '---',
            'name: loader-link-test',
            'description: loader link test',
            '---',
            'test',
        ].join('\n'));
        fs.writeFileSync(path.join(outside, 'secret.md'), 'secret');
        fs.symlinkSync(outside, path.join(root, 'linked'), 'dir');

        clearSkillsCache();
        assert.equal(readSkillFile('loader-link-test', 'linked/secret.md'), null);
    } finally {
        clearSkillsCache();
        fs.rmSync(root, {recursive: true, force: true});
        fs.rmSync(outside, {recursive: true, force: true});
    }
});

test('frontmatter 支持引号与 YAML 块标量', () => {
    const frontmatter = [
        'name: "quoted-name"',
        "title: 'it''s'",
        'description: >-',
        '  第一行',
        '  第二行',
        '',
        '  第二段',
        'literal: |',
        '  a',
        '    b',
        'plain: value',
    ].join('\n');
    assert.equal(frontmatterField(frontmatter, 'name'), 'quoted-name');
    assert.equal(frontmatterField(frontmatter, 'title'), "it's");
    assert.equal(frontmatterField(frontmatter, 'description'), '第一行 第二行\n第二段');
    assert.equal(frontmatterField(frontmatter, 'literal'), 'a\n  b');
    assert.equal(frontmatterField(frontmatter, 'plain'), 'value');
    assert.equal(frontmatterField(frontmatter, 'missing'), null);
});

test('只加载项目目录下的 Skills，不读用户主目录', () => {
    const project = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-project-'));
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-home-'));
    const saved = { HOME: process.env.HOME, USERPROFILE: process.env.USERPROFILE };
    const write = (root: string, name: string) => {
        fs.mkdirSync(path.join(root, '.agents', 'skills', name), { recursive: true });
        fs.writeFileSync(path.join(root, '.agents', 'skills', name, 'SKILL.md'), `---\nname: ${name}\ndescription: >\n  ${name} 的说明\n---\nbody`);
    };
    try {
        write(project, 'project-skill');
        write(home, 'home-skill');
        process.env.HOME = home;
        process.env.USERPROFILE = home;
        const skills = loadSkills(project);
        assert.deepEqual(skills.map((skill) => [skill.name, skill.description]), [['project-skill', 'project-skill 的说明']]);
    } finally {
        process.env.HOME = saved.HOME;
        process.env.USERPROFILE = saved.USERPROFILE;
        if (saved.HOME === undefined) delete process.env.HOME;
        if (saved.USERPROFILE === undefined) delete process.env.USERPROFILE;
        fs.rmSync(project, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
    }
});
