import { describe, expect, it, vi } from 'vitest';
import { en, ru } from '../lib/i18n';
import { api } from './api';
import { session } from './state.svelte';

vi.stubGlobal('location', { hash: '' });

describe('the waiting update', () => {
  it('does not promise a restart right after a recording when other work holds it', () => {
    for (const [dict, word] of [[en, /record/i], [ru, /запис/i]] as const) expect(dict['upd.restartWaiting']).not.toMatch(word);
  });
});
