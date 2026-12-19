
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
    if (e.ctrlKey) return;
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
