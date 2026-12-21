import { describe, expect, it } from 'vitest';
import { keySummary, localEngineLabel } from './Onboarding.svelte';

describe('onboarding summary', () => {
  it('names the key as stored only when one is present', () => {
    expect(keySummary(true, 'stored in Credential Manager', 'not set')).toBe('stored in Credential Manager');
    expect(keySummary(false, 'stored in Credential Manager', 'not set')).toBe('not set');
  });

  it('names the local engine that is installed', () => {
    expect(localEngineLabel(true)).toBe('settings.stt.localCorrected');
    expect(localEngineLabel(false)).toBe('settings.stt.local');
  });
});
