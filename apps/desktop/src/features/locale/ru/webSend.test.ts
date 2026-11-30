import { expect, it } from 'vitest';
import { NANO_WEB_SEND_ERROR_COPY } from '../../../host-api/nanoWebSendClient';
import { translate } from '../language';
import { webSendRu } from './webSend';

it('translates every Continue in Nano Web refusal and keeps the placeholders', () => {
  for (const message of Object.values(NANO_WEB_SEND_ERROR_COPY)) {
    expect(translate(message, 'ru'), message).not.toBe(message);
  }
  for (const [english, russian] of Object.entries(webSendRu)) {
    expect(translate(english, 'ru'), english).toBe(russian);
    expect([...(russian.match(/\{\d\}/g) ?? [])].sort(), english).toEqual([...(english.match(/\{\d\}/g) ?? [])].sort());
  }
});

it('shows one clear entry label in English and in Russian', () => {
  expect(translate('Continue in Nano Web', 'en')).toBe('Continue in Nano Web');
  expect(translate('Continue in Nano Web', 'ru')).toBe('Продолжить в Nano Web');
});
