/**
 * Skills Loader
 * 动态加载 .agents/skills/ 目录下的 SKILL.md 文件
 *
 * 支持渐进式披露（Progressive Disclosure）：
 * - 第一层（Catalog）：name + description（~50-100 tokens per Skill）
 * - 第二层（Instructions）：完整 SKILL.md body（<5000 tokens）
 * - 第三层（Resources）：references/, scripts/, assets/ 中的文件
 */

import fs from 'fs';
import path from 'path';
import {getAppHome} from '../home';

/**
 * Skill 元数据（渐进式披露第一层）
 * 只包含 name 和 description，用于 catalog 展示
 */
export interface SkillMeta {
    name: string;
    description: string;
}

/**
 * Skill 完整定义（渐进式披露第二层）
 */
export interface Skill extends SkillMeta {
    location: string;     // SKILL.md 文件绝对路径
    content: string;      // SKILL.md body 内容（不含 frontmatter）
    baseDir: string;      // Skill 目录路径
    resources: string[];  // 可用资源文件列表
}

/** 去掉 YAML 标量两端成对的引号；双引号按 JSON 规则反转义 */
function unquote(value: string): string {
    if (value.length >= 2 && value.startsWith('"') && value.endsWith('"')) {
        try {
            return JSON.parse(value) as string;
        } catch {
            return value.slice(1, -1);
        }
    }
    if (value.length >= 2 && value.startsWith("'") && value.endsWith("'")) return value.slice(1, -1).replace(/''/g, "'");
    return value;
}

/**
 * 读取 frontmatter 中的一个顶层字段。
 * 支持单行值（可带引号）与块标量：> / >- / >+ 折叠为一行，| / |- / |+ 保留换行
 */
export function frontmatterField(frontmatter: string, key: string): string | null {
    const lines = frontmatter.split(/\r?\n/);
    const index = lines.findIndex((line) => line.startsWith(`${key}:`));
    if (index === -1) return null;
    const rest = lines[index].slice(key.length + 1).trim();
    const block = /^([>|])[+-]?$/.exec(rest);
    if (!block) return rest ? unquote(rest) : null;

    // 块标量：收集后续缩进行（空行保留为段落分隔），遇到顶格行结束
    const body: string[] = [];
    for (const line of lines.slice(index + 1)) {
        if (line.trim() && !/^\s/.test(line)) break;
        body.push(line);
    }
    const indent = Math.min(...body.filter((line) => line.trim()).map((line) => line.length - line.trimStart().length));
    const text = body.map((line) => (line.trim() ? line.slice(indent) : '')).join('\n').trim();
    if (block[1] === '|') return text || null;
    // 折叠：段内换行变空格，空行变换行
    return text.split(/\n{2,}/).map((paragraph) => paragraph.replace(/\n/g, ' ')).join('\n') || null;
}

/**
 * 解析 SKILL.md 文件的 frontmatter
 */
function parseSkillFile(filePath: string): Skill | null {
    try {
        const content = fs.readFileSync(filePath, 'utf8');

        // 解析 frontmatter
        const frontmatterMatch = content.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n([\s\S]*)$/);
        if (!frontmatterMatch) {
            console.warn(`[Skill] 无法解析 frontmatter: ${filePath}`);
            return null;
        }

        const [, frontmatter, body] = frontmatterMatch;

        // 解析 name 和 description
        const name = frontmatterField(frontmatter, 'name')?.trim();
        const description = frontmatterField(frontmatter, 'description')?.trim();

        if (!name || !description) {
            console.warn(`[Skill] 缺少 name 或 description: ${filePath}`);
            return null;
        }

        // 验证 name 格式
        if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(name)) {
            console.warn(`[Skill] name 格式无效: ${name}`);
        }

        const baseDir = path.dirname(filePath);

        // 列出资源文件
        const resources = listResources(baseDir);

        return {
            name,
            description,
            location: filePath,
            content: body.trim(),
            baseDir,
            resources,
        };
    } catch (error) {
        console.error(`[Skill] 加载失败: ${filePath}`, error);
        return null;
    }
}

/**
 * 列出目录下的资源文件
 */
export function listResources(baseDir: string): string[] {
    const resources: string[] = [];

    const walk = (directory: string, prefix = ''): void => {
        let entries: fs.Dirent[];
        try {
            entries = fs.readdirSync(directory, {withFileTypes: true});
        } catch (error) {
            console.error(`[Skill] 列出资源失败: ${directory}`, error);
            return;
        }

        entries.sort((a, b) => a.name.localeCompare(b.name));
        for (const entry of entries) {
            if (entry.isSymbolicLink()) {
                continue;
            }
            const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
            if (entry.isFile() && relative !== 'SKILL.md') {
                resources.push(relative);
            } else if (entry.isDirectory() && !entry.name.startsWith('.')) {
                walk(path.join(directory, entry.name), relative);
            }
        }
    };

    walk(baseDir);

    return resources;
}

/**
 * 扫描目录下的所有 Skills
 */
function scanSkillsDirectory(baseDir: string): Skill[] {
    const skills: Skill[] = [];

    if (!fs.existsSync(baseDir)) {
        return skills;
    }

    try {
        const entries = fs.readdirSync(baseDir, {withFileTypes: true});

        for (const entry of entries) {
            if (entry.isDirectory() && !entry.name.startsWith('.')) {
                const skillFile = path.join(baseDir, entry.name, 'SKILL.md');
                if (fs.existsSync(skillFile)) {
                    const skill = parseSkillFile(skillFile);
                    if (skill) {
                        skills.push(skill);
                    }
                }
            }
        }
    } catch (error) {
        console.error(`[Skill] 扫描目录失败: ${baseDir}`, error);
    }

    return skills;
}

/**
 * 加载项目级 Skills（<项目目录>/.agents/skills）
 *
 * 只读项目目录，不读用户主目录下的 ~/.agents/skills：那里是用户给其他 AI 工具装的 Skill，
 * 与本应用无关，混入后会污染系统提示。项目目录默认取 process.cwd()：Next.js 以项目根目录为工作目录运行，
 * 打包后的 __dirname 指向 .next 内部，不是更可靠的锚点；设置 OH_MY_SAGE_HOME 时改用该目录。
 */
export function loadSkills(projectDir: string = getAppHome()): Skill[] {
    const skillsMap = new Map<string, Skill>();

    const projectSkillsDir = path.join(projectDir, '.agents', 'skills');
    const projectSkills = scanSkillsDirectory(projectSkillsDir);
    for (const skill of projectSkills) {
        if (skillsMap.has(skill.name)) {
            console.warn(`[Skill] 名称重复，忽略: ${skill.location}`);
            continue;
        }
        skillsMap.set(skill.name, skill);
        console.log(`[Skill] 已加载: ${skill.name}`);
    }

    const skills = Array.from(skillsMap.values());
    console.log(`[Skill] 共加载 ${skills.length} 个 Skills`);
    return skills;
}

// 全局缓存
let cachedSkills: Skill[] | null = null;

/**
 * 获取 Skills（带缓存）
 */
export function getSkills(): Skill[] {
    if (cachedSkills === null) {
        cachedSkills = loadSkills();
    }
    return cachedSkills;
}

/**
 * 获取 Skill 元数据列表（渐进式披露第一层）
 * 只返回 name 和 description
 */
export function getSkillCatalog(): SkillMeta[] {
    return getSkills().map(s => ({
        name: s.name,
        description: s.description,
    }));
}

/**
 * 根据名称获取 Skill
 */
export function getSkillByName(name: string): Skill | null {
    return getSkills().find(s => s.name === name) || null;
}

/**
 * 格式化 Skill catalog 为系统提示（渐进式披露第一层）
 * 只包含 name 和 description
 */
export function formatSkillCatalogForPrompt(): string {
    const catalog = getSkillCatalog();

    if (catalog.length === 0) {
        return '';
    }

    let prompt = '\n\n## 可用的 Skills\n\n';
    prompt += '以下 Skills 提供了特定任务的专业指导。\n';
    prompt += '当任务匹配某个 Skill 的描述时，使用 activate_skill 工具加载其完整内容。\n\n';

    for (const skill of catalog) {
        prompt += `- **${skill.name}**: ${skill.description}\n`;
    }

    return prompt;
}

/**
 * 格式化 Skill 完整内容（渐进式披露第二层）
 * 包含 SKILL.md body 和可用资源列表
 */
export function formatSkillContent(skill: Skill): string {
    let content = `# Skill: ${skill.name}\n\n`;
    content += skill.content;

    // 添加资源列表
    if (skill.resources.length > 0) {
        content += '\n\n## 可用资源文件\n\n';
        for (const resource of skill.resources) {
            content += `- ${resource}\n`;
        }
        content += '\n使用 read_skill_file 工具读取这些文件。';
    }

    return content;
}

/**
 * 读取 Skill 目录中的文件（渐进式披露第三层）
 */
export function readSkillFile(skillName: string, filePath: string): string | null {
    const skill = getSkillByName(skillName);
    if (!skill) {
        console.error(`[Skill] Skill 不存在: ${skillName}`);
        return null;
    }

    const absolutePath = path.resolve(skill.baseDir, filePath);
    const relativePath = path.relative(skill.baseDir, absolutePath);

    // 安全检查：确保引用在 Skill 目录内
    if (relativePath.startsWith('..') || path.isAbsolute(relativePath)) {
        console.warn(`[Skill] 引用路径超出 Skill 目录: ${filePath}`);
        return null;
    }

    try {
        if (fs.existsSync(absolutePath)) {
            const realBaseDir = fs.realpathSync(skill.baseDir);
            const realPath = fs.realpathSync(absolutePath);
            const realRelativePath = path.relative(realBaseDir, realPath);
            if (realRelativePath.startsWith('..') || path.isAbsolute(realRelativePath)) {
                console.warn(`[Skill] 符号链接路径超出 Skill 目录: ${filePath}`);
                return null;
            }
            return fs.readFileSync(absolutePath, 'utf8');
        } else {
            console.warn(`[Skill] 文件不存在: ${absolutePath}`);
        }
    } catch (error) {
        console.error(`[Skill] 读取文件失败: ${absolutePath}`, error);
    }

    return null;
}

/**
 * 清除缓存
 */
export function clearSkillsCache(): void {
    cachedSkills = null;
}
