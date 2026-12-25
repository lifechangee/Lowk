import { api } from './api';
import { hrefs, router } from './router.svelte';
import { showNotice, ui } from './state.svelte';

export async function followNav(): Promise<void> {
  const r = await api.navTake().catch(() => null);
  if (!r) return;
  if (r.kind === 'notice') { showNotice(r.code); return; }
  if (r.kind === 'engine') { ui.engineNeeded = r.need; return; }
  if (r.kind === 'settings') { router.go(hrefs.settings(r.page as never)); return; }
  const s = r.source;
  router.go(s.kind === 'doc' ? hrefs.doc(s.id, s.page) : s.kind === 'instructions' ? hrefs.folder(s.id, 'instructions') : hrefs.call(s.id, s.at_s));
}
