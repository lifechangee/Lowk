export function arrowFocus(e: KeyboardEvent, box: Element): void {
  const items = [...box.querySelectorAll('button')];
  const at = items.indexOf(document.activeElement as HTMLButtonElement);
  const to = { Home: 0, End: items.length - 1, ArrowDown: at + 1, ArrowUp: at - 1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  items[(to + items.length) % items.length]?.focus();
}
