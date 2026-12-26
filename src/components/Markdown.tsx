'use client';

import React from 'react';
import ReactMarkdown, {type Components} from 'react-markdown';
import remarkGfm from 'remark-gfm';
import {useUi} from '@/i18n/ui';

/**
 * 图片不直接加载：模型输出或工具结果里的远程图片会在打开页面时向外部地址发请求（可被用来外传对话内容），
 * 这里改成一个需要手动点击的链接
 */
export const markdownComponents: Components = {
    img: function ImageLink({src, alt}) {
        const t = useUi();
        const href = typeof src === 'string' ? src : '';
        const label = `[${t.image}] ${alt || href || ''}`.trim();
        if (!href) return <span>{label}</span>;
        return <a href={href} target="_blank" rel="noopener noreferrer nofollow">{label}</a>;
    },
};

export default function Markdown({content}: { content: string }) {
    if (!content) return null;
    return (
        <ReactMarkdown remarkPlugins={[remarkGfm]} components={markdownComponents}>{content}</ReactMarkdown>
    );
}
