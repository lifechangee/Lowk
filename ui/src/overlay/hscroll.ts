// A single-row, horizontally scrolling strip (the source chips under an answer). Vertical wheel / trackpad
// motion over the strip scrolls it sideways while it can move that way; at either end the event passes on so the
// answer itself keeps scrolling. `data-fade-l` / `data-fade-r` mark the edges that still hide content (CSS fades them).

/** Horizontal scroll step for a wheel event over a strip, or 0 when the event should pass on to the parent. */
export function wheelToX(deltaX: number, deltaY: number, scrollLeft: number, maxScroll: number): number {
  if (maxScroll <= 0) return 0;
  const d = Math.abs(deltaX) > Math.abs(deltaY) ? deltaX : deltaY;
  if (!d) return 0;
  if (d < 0 && scrollLeft <= 0) return 0;
  if (d > 0 && scrollLeft >= maxScroll - 0.5) return 0;
  return d;
}

export function hscroll(node: HTMLElement) {
  node.setAttribute('data-hscroll', '');
  const fade = () => {
    const max = node.scrollWidth - node.clientWidth;
    node.toggleAttribute('data-fade-l', max > 1 && node.scrollLeft > 1);
    node.toggleAttribute('data-fade-r', max > 1 && node.scrollLeft < max - 1);
  };
  const wheel = (e: WheelEvent) => {
    if (e.ctrlKey) return; // the global Ctrl-wheel handler scrolls the nearest vertical scroller
    const d = wheelToX(e.deltaX, e.deltaY, node.scrollLeft, node.scrollWidth - node.clientWidth);
    if (!d) return;
    e.preventDefault();
    e.stopPropagation();
    node.scrollLeft += e.deltaMode === 1 ? d * 16 : d;
  };
  node.addEventListener('scroll', fade, { passive: true });
  node.addEventListener('wheel', wheel, { passive: false });
  let raf = 0;
  const ro = new ResizeObserver(() => {
    cancelAnimationFrame(raf);
    raf = requestAnimationFrame(fade);
  });
  ro.observe(node);
  const mo = new MutationObserver(fade);
  mo.observe(node, { childList: true, subtree: true, characterData: true });
  fade();
  return {
    destroy() {
      node.removeEventListener('scroll', fade);
      node.removeEventListener('wheel', wheel);
      cancelAnimationFrame(raf);
      ro.disconnect();
      mo.disconnect();
    },
  };
}
