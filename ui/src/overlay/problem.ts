import type { AiIssue, SystemIssue } from '../lib/ipc/bindings';
import { et, ot, type OKey } from './i18n';
import { sttRefused, type OverlayStore } from './store.svelte';
import type { Lang } from '../lib/i18n';

export type SettingsPage = 'providers' | 'network' | 'permissions';
export interface Problem {
  id: string;
  text: string;
  settings?: SettingsPage;
  retry?: boolean;
}

const REFUSED: Record<string, [OKey, SettingsPage?]> = {
  api_key_missing: ['overlay.answer.noKey', 'providers'],
  api_key_rejected: ['overlay.answer.badKey', 'providers'],
  provider_blocked: ['overlay.answer.blocked', 'network'],
  local_only_blocked: ['overlay.answer.localOnly', 'providers'],
  image_local_only: ['overlay.answer.imageLocalOnly', 'providers'],
  image_too_large: ['overlay.answer.imageTooLarge'],
  no_vision: ['overlay.answer.noVision', 'providers'],
};
const SYSTEM: Record<SystemIssue, OKey> = { no_permission: 'overlay.sys.denied', failed: 'overlay.sys.failed', silent: 'overlay.sys.silent' };
const ISSUE_IN_SETTINGS: AiIssue[] = ['credit', 'unavailable'];

export function sttRefusal(store: OverlayStore) {
  return !store.cloudCut && store.sttError && sttRefused(store.sttError) ? store.sttError : null;
}

function aiOutOfCredit(store: OverlayStore): { service: string | null } | null {
  const code = store.answerError ? store.errorCode : null;
  if (code === 'no_credit') return { service: store.errorService };
  const overridden = code === 'network' || code === 'my_answer_empty' || (code !== null && code in REFUSED);
  return store.aiIssue === 'credit' && !overridden ? { service: store.aiService } : null;
}

function noCredit(lang: Lang, ...services: (string | null)[]): string {
  const [a, b] = services.filter((s) => s !== null);
  if (a && b) return ot('overlay.noCredit.both', lang, { a, b });
  if (!a) return ot('overlay.noCredit.unnamed', lang);
  return ot(services.length > 1 ? 'overlay.noCredit.andProvider' : 'overlay.noCredit', lang, { a });
}

function keyText(lang: Lang, missing: boolean, service: string | null): string {
  if (missing) return service ? ot('overlay.answer.noKey', lang, { a: service }) : et('error.api_key_missing', lang);
  return service ? ot('overlay.badKey', lang, { a: service }) : ot('overlay.answer.badKey', lang);
}

export function answerProblem(store: OverlayStore): Problem | null {
  const lang = store.lang;
  const code = store.answerError ? store.errorCode : null;
  const id = 'answer';
  const ai = aiOutOfCredit(store);
  if (ai) {
    const stt = sttRefusal(store);
    const text = stt?.code === 'no_credit' ? noCredit(lang, stt.service ?? null, ai.service) : noCredit(lang, ai.service);
    return { id, text, settings: 'providers' };
  }
  if (code === 'my_answer_empty') return { id, text: et('error.my_answer_empty', lang) };
  const refused = code ? REFUSED[code] : undefined;
  if (refused) {
    const text = code === 'api_key_missing' || code === 'api_key_rejected' ? keyText(lang, code === 'api_key_missing', store.errorService) : ot(refused[0], lang);
    return { id, text, settings: refused[1] };
  }
  const offline = ot(store.hasAnswered ? 'overlay.answer.offline' : 'overlay.answer.offlineFirst', lang);
  if (store.aiIssue === 'offline' || code === 'network') return { id, text: offline, retry: true };
  if (store.aiIssue === 'key' || store.aiIssue === 'no_key') return { id, text: keyText(lang, store.aiIssue === 'no_key', store.aiService), settings: 'providers' };
  if (store.aiIssue) return { id, text: et(`ai.down.${store.aiIssue}`, lang), ...(ISSUE_IN_SETTINGS.includes(store.aiIssue) ? { settings: 'providers' as const } : { retry: true }) };
  return code ? { id, text: ot('overlay.answer.error', lang), retry: true } : null;
}

export function problems(store: OverlayStore): Problem[] {
  const lang = store.lang;
  const out: Problem[] = [];
  const answer = store.hasAnswered ? answerProblem(store) : null;
  if (store.audioLost) {
    const gone = ot('overlay.audioLost', lang);
    const next = store.stopAfterLostMin > 0 ? ot('overlay.audioLostAutoStop', lang, { n: store.stopAfterLostMin }) : ot('overlay.audioLostStop', lang);
    out.push({ id: 'audio-lost', text: answer ? gone : `${gone}. ${next}` });
  }
  if (answer) out.push(answer);
  if (store.systemIssue && !store.audioLost) out.push({ id: 'system-sound', text: ot(SYSTEM[store.systemIssue], lang), ...(store.systemIssue === 'no_permission' ? { settings: 'permissions' as const } : {}) });
  if (store.cloudCut) out.push({ id: 'cloud-cut', text: ot('overlay.cloudCut', lang) });
  else if (store.sttError && !store.sttError.recoverable) {
    const refusal = sttRefusal(store);
    const service = refusal?.service ?? null;
    if (refusal?.code !== 'no_credit') out.push({ id: 'stt-failed', text: refusal ? ot('overlay.badKey', lang, { a: service ?? '' }) : ot('overlay.sttFailed', lang), settings: 'providers' });
    else if (!aiOutOfCredit(store)) out.push({ id: 'stt-failed', text: noCredit(lang, service), settings: 'providers' });
  }
  else if (store.sttError) out.push({ id: 'stt-restarting', text: ot('overlay.sttRestarting', lang) });
  const speech = out.findIndex((p) => p.id === 'stt-failed');
  const ai = store.hasAnswered ? answer : store.streaming ? null : answerProblem(store);
  if (speech >= 0 && ai?.settings === 'providers') {
    const [{ id, text }] = out.splice(speech, 1) as [Problem];
    out.splice(answer ? out.indexOf(answer) : speech, 0, { id, text });
  }
  if (store.sttDropped && !store.cloudCut) out.push({ id: 'stt-dropped', text: ot('overlay.sttDropped', lang) });
  if (store.notice) out.push({ id: 'app-notice', text: et(`error.${store.notice}` as Parameters<typeof et>[0], lang) });
  if (store.followOff) out.push({ id: 'follow-off', text: ot('overlay.followOff', lang), settings: 'permissions' });
  if (store.holdDegraded) out.push({ id: 'hold-degraded', text: ot('overlay.hint.degraded', lang, { key: store.keys.click === '⌃' ? 'Ctrl' : store.keys.click }), settings: 'permissions' });
  return out;
}
