import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { en, ru } from '../lib/i18n';
import { BUILTIN_TEMPLATES, bindSlot, defaultId, draftOf, duplicate, fillNames, isBuiltin, keepDraft, move, newTemplate, restoreBuiltins, validate, visible } from './templates';

const base = () => [...BUILTIN_TEMPLATES, { id: 'obj', names: { ru: 'Возражение', en: 'Objection' }, instruction: 'Ответь', vision: false, reasoning: null }];
const ids = (l: { id: string }[]) => l.map((t) => t.id);

describe('templates page logic', () => {
  it('hides the summary template and falls back to brief for a missing default', () => {
    expect(ids(visible(base()))).toEqual(['brief', 'livecode', 'complement', 'explain', 'say', 'recap', 'obj']);
    expect(defaultId(base(), 'obj')).toBe('obj');
    expect(defaultId(base(), 'gone')).toBe('brief');
  });
  it('provides real short «What to say?» and «Recap» built-ins without phantom templates', () => {
    expect(ids(BUILTIN_TEMPLATES)).toContain('say');
    expect(ids(BUILTIN_TEMPLATES)).toContain('recap');
    expect(ids(BUILTIN_TEMPLATES)).not.toContain('factcheck');
    expect(ids(BUILTIN_TEMPLATES)).not.toContain('followup');
    expect(BUILTIN_TEMPLATES.find((t) => t.id === 'say')!.instruction).toMatch(/Кратко/);
    expect(BUILTIN_TEMPLATES.find((t) => t.id === 'recap')!.instruction).toMatch(/не более чем в трёх/);
  });
  it('the default template owns the ask_brief bind; brief gets ask_template when not default', () => {
    expect(bindSlot('brief', 'brief')).toEqual({ action: 'ask_brief' });
    expect(bindSlot('obj', 'obj')).toEqual({ action: 'ask_brief' });
    expect(bindSlot('brief', 'obj')).toEqual({ action: 'ask_template', template: 'brief' });
    expect(bindSlot('complement', 'brief')).toEqual({ action: 'ask_complement' });
    expect(bindSlot('obj', 'brief')).toEqual({ action: 'ask_template', template: 'obj' });
  });
  it('validates: non-empty name and instruction, unique names per language', () => {
    const d = (o: object) => ({ ...draftOf(newTemplate(base(), 1)), ...o });
    expect(validate(d({}), base(), 'en')).toEqual(['name', 'instruction']);
    expect(validate(d({ en: 'New', instruction: 'x' }), base(), 'en')).toEqual([]);
    expect(validate(d({ en: ' brief ', instruction: 'x' }), base(), 'en')).toEqual(['nameTaken']);
    expect(validate(d({ ru: 'КРАТКО', instruction: 'x' }), base(), 'ru')).toEqual(['nameTaken']);
    const own = draftOf(base().find((t) => t.id === 'obj')!);
    expect(validate(own, base(), 'en')).toEqual([]);
    expect(fillNames(d({ ru: 'Только' }), 'ru')).toMatchObject({ ru: 'Только', en: 'Только' });
  });
  it('duplicates after the original with a free name, moves among visible ones, restores built-ins', () => {
    const dup = duplicate(base(), 'obj', 'c1');
    expect(ids(dup)).toEqual(['brief', 'livecode', 'complement', 'summary', 'explain', 'say', 'recap', 'obj', 'c1']);
    expect(dup.find((t) => t.id === 'c1')!.names).toEqual({ ru: 'Возражение (копия)', en: 'Objection (copy)' });
    expect(duplicate(dup, 'obj', 'c2').find((t) => t.id === 'c2')!.names.en).toBe('Objection (copy)+');
    expect(ids(move(base(), 'obj', -1))).toEqual(['brief', 'livecode', 'complement', 'summary', 'explain', 'say', 'obj', 'recap']);
    expect(ids(move(base(), 'brief', -1))).toEqual(ids(base()));
    const edited = base().map((t) => (t.id === 'brief' ? { ...t, instruction: 'x' } : t)).filter((t) => t.id !== 'complement');
    const r = restoreBuiltins(edited);
    expect(r.find((t) => t.id === 'brief')!.instruction).toBe(BUILTIN_TEMPLATES[0]!.instruction);
    expect(ids(r)).toContain('complement');
    expect(ids(r)).toContain('obj');
  });
  it('has RU and EN strings for every template key', () => {
    for (const k of Object.keys(ru).filter((x) => x.startsWith('m.tpl.'))) expect(en[k as keyof typeof en], k).toBeTruthy();
  });
});

describe('J12 built-in templates', () => {
  const core = readFileSync(new URL('../../../crates/lowk-types/src/settings.rs', import.meta.url), 'utf8');
  it('offers no delete for the ones the core puts back', () => {
    for (const id of ['brief', 'complement', 'summary', 'say', 'recap', 'explain', 'livecode']) expect(isBuiltin(id), id).toBe(true);
  });
  it('matches the texts of the core, so reset brings back the original', () => {
    for (const t of BUILTIN_TEMPLATES) for (const s of [t.names.ru, t.names.en, t.instruction]) expect(core, t.id).toContain(`"${s}"`);
  });
});

describe('J17 a draft left for another row', () => {
  const saved = draftOf(BUILTIN_TEMPLATES[0]!);
  it('is kept while it differs from the saved text and dropped when it does not', () => {
    const edited = { ...saved, instruction: 'half typed' };
    expect(keepDraft({}, 'brief', edited, saved)).toEqual({ brief: edited });
    expect(keepDraft({ brief: edited }, 'brief', saved, saved)).toEqual({});
    expect(keepDraft({ brief: edited }, 'say', null, saved)).toEqual({ brief: edited });
  });
});
