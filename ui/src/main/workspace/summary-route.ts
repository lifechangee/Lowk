import type { Settings } from '../../lib/ipc';

export type SummaryRoute =
  | { kind: 'cloud'; model: string; provider: string }
  | { kind: 'local'; model: string }
  | { kind: 'blocked' };

function localUrl(value: string): boolean {
  try {
    const host = new URL(value).hostname.toLowerCase().replace(/^\[|\]$/g, '');
    if (host === 'localhost' || host.endsWith('.localhost') || host.endsWith('.local') || host === '::1') return true;
    const octets = host.split('.').map(Number);
    if (octets.length !== 4 || octets.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return false;
    return octets[0] === 127 || octets[0] === 10 || (octets[0] === 192 && octets[1] === 168) || (octets[0] === 172 && octets[1]! >= 16 && octets[1]! <= 31);
  } catch { return false; }
}

function ollamaCloud(model: string): boolean {
  const colon = model.trim().lastIndexOf(':');
  const tag = model.trim().slice(colon + 1).toLowerCase();
  return colon >= 0 && (tag === 'cloud' || (!tag.includes('/') && tag.endsWith('-cloud')));
}

export function summaryRoute(llm: Settings['llm'] | undefined, allowCloud: boolean, pinnedProvider?: string | null): SummaryRoute {
  const provider = llm?.provider ?? 'openrouter';
  const picked = llm?.model ?? '';
  const baseUrl = llm?.base_url ?? '';
  const localModel = (llm?.local_model ?? '').trim();
  const localBase = llm?.local_base_url ?? '';
  const program = provider === 'ollama' || provider === 'lmstudio' || provider === 'llama_server';
  const ownAddress = localBase.trim();
  const model = program && !picked.trim() ? localModel : picked;
  const providerLocal = program
    ? ownAddress === '' || localUrl(ownAddress)
    : provider === 'custom' && localUrl(baseUrl);
  if (providerLocal && !ollamaCloud(model)) return { kind: 'local', model };
  if (!allowCloud) {
    if (providerLocal || !localModel || !localUrl(localBase) || ollamaCloud(localModel)) return { kind: 'blocked' };
    return { kind: 'local', model: localModel };
  }
  return { kind: 'cloud', model: program || providerLocal ? model : (llm?.summary_model ?? model), provider: (program || providerLocal) && ollamaCloud(model) ? 'Ollama Cloud' : provider === 'openrouter' ? (pinnedProvider || 'OpenRouter') : provider === 'deepseek' ? 'DeepSeek' : 'custom' };
}
