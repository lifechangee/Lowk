import { describe, expect, it } from 'vitest';
import { en } from '../../lib/i18n';
import { capturePatch, keepsEngine, keySummary, modelLabel, speechLabel } from './Onboarding.svelte';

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
  it('names the model readably', () => {
    expect(modelLabel('deepseek/deepseek-v4.1-flash-1017')).toBe('DeepSeek V4.1 Flash');
    expect(modelLabel('anthropic/claude-haiku-5.5')).toBe('Claude Haiku 5.5');
    expect(modelLabel('qwen3:8b')).toBe('Qwen3 8b');
    expect(modelLabel('')).toBe('—');
  });
  it('names the engine that is set, local and corrected included', () => {
    const all = [{ id: 'nemotron-3.5-asr', name: 'NVIDIA Nemotron', kind: 'local' }, { id: 'deepgram', name: 'Deepgram', kind: 'cloud' }];
    expect(speechLabel(all, 'nemotron-3.5-asr', true)).toBe(en['settings.stt.localCorrected']);
    expect(speechLabel(all, 'nemotron-3.5-asr', false)).toBe(en['settings.stt.local']);
    expect(speechLabel(all, 'deepgram', true)).toBe('Deepgram');
    expect(speechLabel(all, '', true)).toBe('—');
  });
});
