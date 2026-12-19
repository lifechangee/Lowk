import type { Component } from 'svelte';

export type View = Component<never>;
export type Loader = () => Promise<{ default: View }>;

export const LOADING_DELAY_MS = 150;

const loaded = new WeakMap<Loader, View>();

export const peekView = (l: Loader): View | undefined => loaded.get(l);

export async function loadView(l: Loader): Promise<View> {
  const hit = loaded.get(l);
  if (hit) return hit;
  const m = await l();
  loaded.set(l, m.default);
  return m.default;
}

export const views = {
  onboarding: () => import('./onboarding/Onboarding.svelte'),
  settings: () => import('./settings/SettingsView.svelte'),
  search: () => import('./search/SearchPage.svelte'),
  newCall: () => import('./NewCallPopover.svelte'),
  palette:() => import('./search/SearchPalette.svelte'),
  tour: () => import('./tour/TourCoach.svelte'),
  folder: () => import('./workspace/FolderView.svelte'),
  call: () => import('./workspace/CallPage.svelte'),
  live: () => import('./workspace/LivePage.svelte'),
  doc: () => import('./workspace/DocPage.svelte'),
} satisfies Record<string, Loader>;
