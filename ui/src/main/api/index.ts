import { TauriBackend } from './tauri';
import type { Backend } from './types';

export * from './types';

export const hasTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

async function makeApi(): Promise<Backend> {
  if (hasTauri) return new TauriBackend();
  if (import.meta.env.DEV) return new (await import('./mock')).MockBackend();
  throw new Error('Lowk runs only inside its app window');
}

export const api: Backend = await makeApi();
