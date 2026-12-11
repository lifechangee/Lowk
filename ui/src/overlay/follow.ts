// Auto-follow for the overlay's two text areas (subtitle history, AI answer).
// Keeps the newest text in view while it grows; if the person scrolls up (wheel / trackpad, only possible while
// the overlay is clickable) following pauses, and resumes after `idleMs` without scrolling (Infinity = only when
// they scroll back to the end themselves). Reports `{ overflow, atEnd }` so the component can show «ещё ↓».
export interface FollowOpts {
  idleMs: number;
  /** Follow the end of this text element; later siblings (message footer) never pull it out of view. */
  endSelector?: string;
  /**
   * The message is complete. Unless the person scrolled during the stream, the view parks at the START of the
   * answer on a line boundary (or, when only the footer overflows, at the end so the footer is whole), instead of
   * being left at the tail of a long text with the top line cut.
   */
  done?: boolean;
  /** Changes with every new message: parking and the reader's "touched" mark start over. */
  epoch?: number;
  onState?: (s: { overflow: boolean; atEnd: boolean; cutTop: boolean }) => void;
}

/** Pixels of slack that still count as "at the end" (sub-pixel layout, fractional scrollTop). */
const SLACK = 4;

export function follow(node: HTMLElement, initial: FollowOpts) {
  let opts = initial;
  let pinned = true;
  let lastSet = -1;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last = '';
  let lastEnd = -1;
  let lastHeight = -1;
  let touched = false; // the person scrolled by hand during this message
  let settled = false;
  let lastSettleHeight = -1;
  let wasDone = !!opts.done;
  let epoch = opts.epoch;

  const textEnd = () => {
    const text = opts.endSelector ? node.querySelector<HTMLElement>(opts.endSelector) : null;
    return text ? text.getBoundingClientRect().bottom - node.getBoundingClientRect().top + node.scrollTop : node.scrollHeight;
  };

  const lineH = () => {
    const l = parseFloat(getComputedStyle(node).lineHeight);
    return Number.isFinite(l) && l > 0 ? l : 0;
  };
  /** Parks a finished message: start of the text on a line boundary; the footer (Copy, sources) is whole when reached. */
  const settle = () => {
    if (touched) return;
    node.style.setProperty('--snap-pad', '0px');
    const need = node.scrollHeight - node.clientHeight;
    const textOver = textEnd() > node.clientHeight + SLACK;
    if (need > SLACK) {
      // pad the end so that the fully scrolled position is a whole number of lines (the top line is never cut there)
      const lh = lineH();
      const snapped = lh ? Math.ceil(need / lh) * lh : need;
      node.style.setProperty('--snap-pad', `${snapped - need}px`);
      node.scrollTop = textOver ? 0 : snapped;
    } else node.scrollTop = 0;
    lastSet = node.scrollTop;
    pinned = false;
    settled = !!node.querySelector('.message-footer');
    report();
  };
  const dist = () => node.scrollHeight - node.clientHeight - node.scrollTop;
  const report = () => {
    const s = { overflow: node.scrollHeight - node.clientHeight > SLACK, atEnd: dist() <= SLACK, cutTop: node.scrollTop > SLACK };
    const key = `${s.overflow}${s.atEnd}${s.cutTop}`;
    if (key === last) return;
    last = key;
    opts.onState?.(s);
  };
  const toEnd = (end = textEnd()) => {
    node.scrollTop = Math.max(0, end - node.clientHeight);
    lastSet = node.scrollTop;
    report();
  };
  const resume = () => {
    clearTimeout(timer);
    timer = undefined;
    pinned = true;
    toEnd(node.scrollHeight); // explicit jump also reveals the message footer
  };
  const onScroll = () => {
    // a finished message the reader moved themselves (wheel, drag, key) is theirs: never parked again
    if (opts.done && node.scrollTop !== lastSet) touched = true;
    if (textEnd() - node.clientHeight - node.scrollTop <= SLACK) {
      pinned = true;
      clearTimeout(timer);
    } else {
      if (node.scrollTop === lastSet) return; // our own scroll, the content grew since
      pinned = false;
      touched = true;
      clearTimeout(timer);
      if (Number.isFinite(opts.idleMs)) timer = setTimeout(resume, opts.idleMs);
    }
    report();
  };
  const onChange = () => {
    const end = textEnd();
    const changed = !opts.endSelector || Math.abs(end - lastEnd) > 0.5 || node.clientHeight !== lastHeight;
    lastEnd = end;
    lastHeight = node.clientHeight;
    if (opts.done && !touched) {
      // the footer arriving or the viewport changing re-parks once; Copy -> Copied (neither) keeps the position
      if (!settled || node.clientHeight !== lastSettleHeight) {
        lastSettleHeight = node.clientHeight;
        settle();
      } else report();
      return;
    }
    // Footer mutations (including Copy -> Copied) must preserve the reader's position.
    if (pinned && changed) toEnd(end);
    else report();
  };

  node.setAttribute('data-follow', '');
  node.addEventListener('scroll', onScroll, { passive: true });
  node.addEventListener('lowk-jump', resume);
  const mo = new MutationObserver(onChange);
  mo.observe(node, { childList: true, subtree: true, characterData: true });
  // not inside the observer callback: parking the message changes the scrollbar / padding (ResizeObserver loop)
  let roRaf = 0;
  const ro = new ResizeObserver(() => {
    cancelAnimationFrame(roRaf);
    roRaf = requestAnimationFrame(onChange);
  });
  ro.observe(node);
  onChange();

  return {
    update(o: FollowOpts) {
      opts = o;
      if (o.epoch !== epoch) {
        epoch = o.epoch;
        wasDone = false;
        touched = false;
        settled = false;
        pinned = true;
        node.style.setProperty('--snap-pad', '0px');
      }
      const done = !!o.done;
      if (done && !wasDone) {
        settled = false;
        lastSettleHeight = -1;
        requestAnimationFrame(() => opts.done && !touched && (settled = false, onChange()));
      } else if (!done && wasDone) {
        touched = false;
        settled = false;
        pinned = true;
        node.style.setProperty('--snap-pad', '0px');
      }
      wasDone = done;
    },
    destroy() {
      clearTimeout(timer);
      cancelAnimationFrame(roRaf);
      mo.disconnect();
      ro.disconnect();
      node.removeEventListener('scroll', onScroll);
      node.removeEventListener('lowk-jump', resume);
    },
  };
}
