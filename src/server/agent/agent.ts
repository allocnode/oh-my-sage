/** Node host for the shared conversation engine. */
import type {Locale} from '@/i18n/locale';
import type {GatewayClient} from '@/core';
import type {NativeGateway} from '../gateway/native';
import {createModel, type ModelConfig, getModelConfigFromEnv} from '../ai/model';
import {createCoreTools} from '../ai/tools-adapter';
import {SYSTEM_PROMPT, ENGLISH_PROMPT} from '../ai/prompts';
import {getSessionStore} from '../session/store';
import {formatSkillCatalogForPrompt} from '../skills/loader';
import {AgentEngine, DEFAULT_CONTEXT_TOKENS} from './engine';

export * from './engine';

/** 读取 LLM_CONTEXT_TOKENS；缺省或不是正数时用默认值 */
export function getContextTokenBudget(): number {
    const raw = Number(process.env.LLM_CONTEXT_TOKENS?.trim());
    return Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : DEFAULT_CONTEXT_TOKENS;
}

export class Agent extends AgentEngine {
    constructor(gateway: GatewayClient | NativeGateway, modelConfig?: ModelConfig, locale: Locale = 'zh') {
        const config = modelConfig || getModelConfigFromEnv();
        super({
            locale,
            model: () => createModel(config),
            temperature: config.temperature,
            systemPrompt: (locale === 'en' ? ENGLISH_PROMPT : SYSTEM_PROMPT) + formatSkillCatalogForPrompt(),
            tools: createCoreTools(gateway, locale),
            sessionStore: getSessionStore(),
            contextTokens: getContextTokenBudget(),
            diagnostic: label => console.error(label),
        });
    }
}
