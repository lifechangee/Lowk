export interface FollowOpts {
  idleMs: number;
  endSelector?: string;
  done?: boolean;
  epoch?: number;
  onState?: (s: { overflow: boolean; atEnd: boolean; cutTop: boolean }) => void;
}

const SLACK = 4;

export function follow(node: HTMLElement, initial: FollowOpts) {
  let opts = initial;
  let pinned = true;
  let lastSet = -1;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last = '';
  let lastEnd = -1;
  let lastHeight = -1;
  let touched = false;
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
  const settle = () => {
    if (touched) return;
    node.style.setProperty('--snap-pad', '0px');
    const need = node.scrollHeight - node.clientHeight;
    const textOver = textEnd() > node.clientHeight + SLACK;
    if (need > SLACK) {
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
    toEnd(node.scrollHeight);
  };
  const onScroll = () => {
    if (opts.done && node.scrollTop !== lastSet) touched = true;
    if (textEnd() - node.clientHeight - node.scrollTop <= SLACK) {
      pinned = true;
      clearTimeout(timer);
    } else {
      if (node.scrollTop === lastSet) return;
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
      if (!settled || node.clientHeight !== lastSettleHeight) {
        lastSettleHeight = node.clientHeight;
        settle();
      } else report();
      return;
    }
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
