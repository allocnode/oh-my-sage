'use client';

import {createContext, useContext} from 'react';
import type {Locale} from './locale';
import {uiMessages, type UiMessages} from './ui-messages';

// The server passes a single locale to both the first render and hydration.
export const UiLocale = createContext<Locale>('zh');

export function useUi(): UiMessages {
    return uiMessages[useContext(UiLocale)];
}

export type {UiMessages} from './ui-messages';
