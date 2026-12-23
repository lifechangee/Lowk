import type { Issue } from './lib/lint';

export interface Known {
  fid: string;
  rule: Issue['rule'] | 'contrast';
  sel: RegExp;
  state?: RegExp;
}

export const KNOWN: Known[] = [
  { fid: 'warning-line-5px', rule: 'grid', sel: /div\.foot$/, state: /moving/ },
];

export function classify(rule: Known['rule'], sel: string, stateKey: string): string | undefined {
  return KNOWN.find((k) => k.rule === rule && k.sel.test(sel) && (!k.state || k.state.test(stateKey)))?.fid;
}
