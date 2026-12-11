import { createContext, useContext } from 'react';
import { BASE_PATH } from '../consts';
import { en, type Messages } from './en';
import { zhCN } from './zh-CN';

export type Locale = 'en' | 'zh-CN';

export const locales: Locale[] = ['en', 'zh-CN'];

const messagesByLocale: Record<Locale, Messages> = { en, 'zh-CN': zhCN };

const pathPrefixes: Record<Locale, string> = { en: '', 'zh-CN': '/zh' };

export function isLocale(value: string): value is Locale {
  return (locales as string[]).includes(value);
}

export function messagesFor(locale: Locale): Messages {
  return messagesByLocale[locale];
}

export function sitePath(locale: Locale, path: string): string {
  return pathPrefixes[locale] + path || '/';
}

export function localePath(locale: Locale, path: string): string {
  return `${BASE_PATH}${sitePath(locale, path)}`;
}

export interface PageInfo {
  locale: Locale;
  path: string;
}

export const PageContext = createContext<PageInfo>({ locale: 'en', path: '/' });

export function usePage(): PageInfo {
  return useContext(PageContext);
}

export function useMessages(): Messages {
  return messagesFor(usePage().locale);
}
