// Lazy main-window screens. Everything except the first-paint path (shell, home/library, router) is its own chunk,
// loaded the first time its route is opened. Loaders are module-level constants: a loaded view is remembered by
// loader identity, so reopening it renders synchronously (no flash, no spinner).
import type { Component } from 'svelte';

// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type View = Component<any>;
export type Loader = () => Promise<{ default: View }>;

/** A loading state is shown only after this long, so fast loads (a local chunk) never flash a spinner. */
export const LOADING_DELAY_MS = 150;

const loaded = new WeakMap<Loader, View>();

/** The view if it is already loaded. */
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
