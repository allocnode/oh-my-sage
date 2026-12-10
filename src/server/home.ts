/**
 * 网页版数据目录
 * 默认取 process.cwd()（Next.js 以项目根目录为工作目录运行）；设置 OH_MY_SAGE_HOME 时改用该目录。
 * Session 存储（.sessionstore/）和项目 Skill（.agents/skills/）都以此为根
 */

import path from 'path';

export function getAppHome(): string {
    const override = process.env.OH_MY_SAGE_HOME?.trim();
    return override ? path.resolve(override) : process.cwd();
}
