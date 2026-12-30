export interface FollowOpts {
  idleMs: number;
  endSelector?: string;
  fromTop?: boolean;
  done?: boolean;
  epoch?: number;
  onState?: (s: { overflow: boolean; atEnd: boolean; cutTop: boolean }) => void;
  onBack?: (awayMs: number) => void;
}

const SLACK = 4;
const LATE_MS = 1500;

export function follow(node: HTMLElement, initial: FollowOpts) {
  let opts = initial;
  let pinned = !opts.fromTop;
  let lastSet = opts.fromTop ? 0 : -1;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last = '';
  let lastEnd = -1;
  let lastHeight = -1;
  let touched = false;
  let settled = false;
  let lastSettleHeight = -1;
  let wasDone = !!opts.done;
  let epoch = opts.epoch;
  let awaySince: number | undefined;
  let held: { el: Element; at: number; from: number } | undefined;

  const textEnd = () => {
    const text = opts.endSelector ? node.querySelector<HTMLElement>(opts.endSelector) : null;
    return text ? text.getBoundingClientRect().bottom - node.getBoundingClientRect().top + node.scrollTop : node.scrollHeight;
  };

  const lineH = () => {
    const l = parseFloat(getComputedStyle(node).lineHeight);
    return Number.isFinite(l) && l > 0 ? l : 0;
  };
  const settle = () => {
    if (touched) return;
    node.style.setProperty('--snap-pad', '0px');
    const need = node.scrollHeight - node.clientHeight;
    if (need > SLACK) {
      const lh = lineH();
      if (lh) node.style.setProperty('--snap-pad', `${Math.ceil(need / lh) * lh - need}px`);
    }
    node.scrollTop = 0;
    lastSet = node.scrollTop;
    pinned = false;
    settled = !!node.querySelector('.message-footer');
    report();
  };
  const contentTop = (el: Element) => el.getBoundingClientRect().top - node.getBoundingClientRect().top + node.scrollTop;
  const hold = () => {
    const top = node.getBoundingClientRect().top;
    const el = pinned || opts.fromTop ? undefined : Array.from(node.children).find((c) => c.getBoundingClientRect().bottom > top);
    held = el && { el, at: contentTop(el), from: node.scrollTop };
  };
  const keep = () => {
    if (pinned || !held?.el.isConnected) return;
    const shift = contentTop(held.el) - held.at;
    if (!shift) return;
    node.scrollTop = held.from + shift;
    lastSet = node.scrollTop;
  };
  const dist = () => node.scrollHeight - node.clientHeight - node.scrollTop;
  const report = () => {
    const s = { overflow: node.scrollHeight - node.clientHeight > SLACK, atEnd: dist() <= SLACK, cutTop: node.scrollTop > SLACK };
    if (!s.atEnd) awaySince ??= performance.now();
    else if (awaySince !== undefined) {
      const away = Math.round(performance.now() - awaySince);
      awaySince = undefined;
      if (away >= LATE_MS) opts.onBack?.(away);
    }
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
    touched = true;
    toEnd(node.scrollHeight);
  };
  const restart = () => {
    touched = false;
    settled = false;
    pinned = !opts.fromTop;
    node.style.setProperty('--snap-pad', '0px');
    if (opts.fromTop) node.scrollTop = lastSet = 0;
  };
  const onScroll = () => {
    if (opts.done && node.scrollTop !== lastSet) touched = true;
    if (node.scrollTop !== lastSet) lastSet = -1;
    if (!(opts.fromTop && node.scrollTop <= SLACK) && textEnd() - node.clientHeight - node.scrollTop <= SLACK) {
      pinned = true;
      clearTimeout(timer);
    } else {
      if (node.scrollTop === lastSet) return;
      pinned = false;
      touched = true;
      clearTimeout(timer);
      if (Number.isFinite(opts.idleMs)) timer = setTimeout(resume, opts.idleMs);
    }
    hold();
    report();
  };
  const onChange = () => {
    const end = textEnd();
    const changed = !opts.endSelector || Math.abs(end - lastEnd) > 0.5 || node.clientHeight !== lastHeight;
    lastEnd = end;
    lastHeight = node.clientHeight;
    if (opts.done && !touched) {
      if (!settled || node.clientHeight !== lastSettleHeight) {
        lastSettleHeight = node.clientHeight;
        settle();
      } else report();
      return;
    }
    keep();
    hold();
    if (pinned && changed) toEnd(end);
    else report();
  };

  node.setAttribute('data-follow', '');
  node.addEventListener('scroll', onScroll, { passive: true });
  node.addEventListener('lowk-jump', resume);
  const mo = new MutationObserver(onChange);
  mo.observe(node, { childList: true, subtree: true, characterData: true });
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
        restart();
      }
      const done = !!o.done;
      if (done && !wasDone) {
        settled = false;
        lastSettleHeight = -1;
        requestAnimationFrame(() => opts.done && !touched && (settled = false, onChange()));
      } else if (!done && wasDone) {
        restart();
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
