import { expect, it } from 'vitest';
import { NANO_WEB_DIALOG_TRANSFER_ERROR_COPY } from '../../../host-api/nanoWebDialogClient';
import { translate } from '../language';
import { webDialogRu } from './webDialog';

it('translates every saved and incoming Web dialog failure and keeps the placeholders', () => {
  for (const message of Object.values(NANO_WEB_DIALOG_TRANSFER_ERROR_COPY)) {
    expect(translate(message, 'ru'), message).not.toBe(message);
  }
  for (const [english, russian] of Object.entries(webDialogRu)) {
    expect(translate(english, 'ru'), english).toBe(russian);
    expect([...(russian.match(/\{\d\}/g) ?? [])].sort(), english).toEqual([...(english.match(/\{\d\}/g) ?? [])].sort());
  }
});

it('shows one clear entry label in English and in Russian', () => {
  expect(translate('Continue a saved Web dialog…', 'en')).toBe('Continue a saved Web dialog…');
  expect(translate('Continue a saved Web dialog…', 'ru')).toBe('Продолжить сохранённый диалог из Web…');
});

it('keeps the incoming context caption apart from the archive fallback', () => {
  expect(translate('Continue with context', 'ru')).toBe('Продолжить с контекстом');
  expect(translate('From archive…', 'ru')).toBe('Из архива…');
  expect(translate('From archive…', 'en')).toBe('From archive…');
});
