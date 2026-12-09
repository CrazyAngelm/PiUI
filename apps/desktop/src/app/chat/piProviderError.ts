/** Provider failures whose native details have been replaced by a safe bridge summary. */
const providerErrors = new Set([
  'The Pi runtime could not authenticate the selected model.',
  'The Pi runtime could not reach the model provider.',
  'The Pi provider address could not be resolved.',
  'The secure connection to the Pi provider failed.',
  'The Pi provider request timed out.',
  'The Pi provider refused the connection.',
  'The Pi model provider is temporarily unavailable.',
  'The model provider reports no credits or quota left on this account.',
  'The selected Pi model is unavailable.',
]);

export function piProviderError(message: string): boolean {
  return providerErrors.has(message);
}
