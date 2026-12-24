import { describe, expect, it } from 'vitest';
import { capturePatch, engineName, keepsEngine, keySummary } from './Onboarding.svelte';

describe('onboarding summary', () => {
  it('names the key as stored only when one is present', () => {
    expect(keySummary(true, 'stored in Credential Manager', 'not set')).toBe('stored in Credential Manager');
    expect(keySummary(false, 'stored in Credential Manager', 'not set')).toBe('not set');
  });

});

describe('J10 the guide run again', () => {
  const was = { mode: 'app' as const, appId: 'us.zoom.xos', langs: ['de', 'en'] };
  it('writes nothing for untouched choices, on Next or on Skip', () => {
    expect(capturePatch(true, was, { ...was }, false)).toEqual({});
    expect(capturePatch(true, was, { ...was, mode: 'system' }, true)).toEqual({});
    expect(keepsEngine(true, 'cloud', 'cloud')).toBe(true);
  });
  it('writes only what was changed', () => {
    expect(capturePatch(true, was, { ...was, langs: ['en'] }, false)).toEqual({ stt: { languages: ['en'], last_languages: [] } });
    expect(Object.keys(capturePatch(true, was, { ...was, mode: 'system' }, false))).toEqual(['capture', 'audio']);
    expect(keepsEngine(true, 'cloud', 'local')).toBe(false);
  });
  it('writes the choices of the first run even when untouched', () => {
    expect(Object.keys(capturePatch(false, was, { ...was }, false))).toEqual(['stt', 'capture', 'audio']);
    expect(Object.keys(capturePatch(false, was, { ...was }, true))).toEqual(['stt', 'capture', 'audio']);
    expect(keepsEngine(false, 'local', 'local')).toBe(false);
  });
  it('names the engine that is set', () => {
    expect(engineName([{ id: 'deepgram', name: 'Deepgram' }], 'deepgram')).toBe('Deepgram');
  });
});
