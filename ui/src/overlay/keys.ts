export interface KeyLabels {
  mark: string;
  pin: string;
  recap: string;
  interactive: string;
  ask: string;
  complement: string;
  shot: string;
  move: string;
  click: string;
  record: string;
}

export function keyLabels(isMac: boolean): KeyLabels {
  return isMac
    ? { mark: '⌘⇧B', pin: '', recap: '', interactive: '⌘⇧I', ask: '⌘↵', complement: '⌘⇧↵', shot: '⌘⇧S', move: '⌥', click: '⌃', record: '⌘⇧R' }
    : { mark: 'Ctrl+Shift+B', pin: '', recap: '', interactive: 'Ctrl+Shift+I', ask: 'Ctrl+Enter', complement: 'Ctrl+Shift+Enter', shot: 'Ctrl+Shift+S', move: 'Alt', click: 'Ctrl', record: 'Ctrl+Shift+R' };
}

export const shortKey = (key: string) => key.replace('Shift', '⇧').replace('Enter', '↵');
