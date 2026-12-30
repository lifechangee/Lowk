import { afterEach, describe, expect, it, vi } from 'vitest';
import { follow } from './follow';

function scroller(fromTop = false) {
  let mutate = () => {};
  let resize = () => {};
  vi.stubGlobal('MutationObserver', class {
    constructor(cb: () => void) { mutate = cb; }
    observe() {}
    disconnect() {}
  });
  vi.stubGlobal('ResizeObserver', class {
    constructor(cb: () => void) { resize = cb; }
    observe() {}
    disconnect() {}
  });
  class Scroller extends EventTarget {
    textHeight = 400;
    footerHeight = 0;
    pad = 0;
    clientHeight = 100;
    children: { isConnected: boolean; getBoundingClientRect(): { top: number; bottom: number } }[] = [];
    style = { setProperty: (name: string, v: string) => { if (name === '--snap-pad') this.pad = parseFloat(v); } };
    top = 0;
    get scrollHeight() { return Math.max(this.clientHeight, this.textHeight + this.footerHeight + (this.footerHeight ? this.pad : 0)); }
    get scrollTop() { return (this.top = Math.min(this.top, this.scrollHeight - this.clientHeight)); }
    set scrollTop(value: number) { this.top = Math.max(0, Math.min(value, this.scrollHeight - this.clientHeight)); }
    setAttribute() {}
    getBoundingClientRect() { return { top: 20 }; }
    querySelector() { return { getBoundingClientRect: () => ({ bottom: 20 + this.textHeight - this.scrollTop }) }; }
    scrollTo(top: number) { this.scrollTop = top; this.dispatchEvent(new Event('scroll')); }
  }
  vi.stubGlobal('getComputedStyle', () => ({ lineHeight: '25px' }));
  vi.stubGlobal('requestAnimationFrame', (cb: () => void) => { cb(); return 1; });
  vi.stubGlobal('cancelAnimationFrame', () => {});
  const node = new Scroller();
  const onState = vi.fn();
  const opts = { idleMs: Infinity, endSelector: '.bt', fromTop, onState };
  const action = follow(node as unknown as HTMLElement, opts);
  return { node, action, onState, opts, mutate: () => mutate(), resize: () => resize() };
}

afterEach(() => vi.unstubAllGlobals());

describe('answer text follow', () => {
  it('follows growing text but never scrolls farther for the footer', () => {
    const { node, action, mutate, onState } = scroller();
    expect(node.scrollTop).toBe(300);
    node.textHeight += 50;
    mutate();
    expect(node.scrollTop).toBe(350);
    node.footerHeight = 100;
    mutate();
    expect(node.scrollTop).toBe(350);
    expect(onState).toHaveBeenLastCalledWith({ overflow: true, atEnd: false, cutTop: true });
    action.destroy();
  });

  it('reports the end being out of view only when it lasted 1500 ms or more', () => {
    let now = 0;
    vi.stubGlobal('performance', { now: () => now });
    const { node, action, opts } = scroller();
    const onBack = vi.fn();
    action.update({ ...opts, fromTop: false, onBack });
    for (const away of [1499, 1500]) {
      node.scrollTo(0);
      now += away;
      node.scrollTo(300);
    }
    expect(onBack.mock.calls).toEqual([[1500]]);
    action.destroy();
  });

  it('keeps the line a reader scrolled to when older lines leave, without restarting the pause', () => {
    vi.useFakeTimers();
    const { node, action, mutate, opts } = scroller();
    const line = () => {
      const el = {
        isConnected: true,
        getBoundingClientRect: () => {
          const top = 20 + node.children.indexOf(el) * 25 - node.scrollTop;
          return { top, bottom: top + 25 };
        },
      };
      return el;
    };
    node.children = Array.from({ length: 16 }, line);
    action.update({ ...opts, fromTop: false, idleMs: 4000 });
    node.scrollTo(100);
    const read = node.children[4]!;
    vi.advanceTimersByTime(3000);
    node.children.shift()!.isConnected = false;
    node.children.push(line());
    mutate();
    node.dispatchEvent(new Event('scroll'));
    expect(node.scrollTop).toBe(75);
    expect(read.getBoundingClientRect().top).toBe(20);
    vi.advanceTimersByTime(1000);
    expect(node.scrollTop).toBe(300);
    action.destroy();
    vi.useRealTimers();
  });

  it('does not subtract twice when the browser has already clamped near the end', () => {
    const { node, action, mutate, opts } = scroller();
    const line = (height: number) => {
      const el = {
        height,
        isConnected: true,
        getBoundingClientRect: () => {
          const top = 20 + node.children.slice(0, node.children.indexOf(el)).reduce((sum, c) => sum + (c as typeof el).height, 0) - node.scrollTop;
          return { top, bottom: top + height };
        },
      };
      return el;
    };
    node.children = [line(100), ...Array.from({ length: 48 }, () => line(20))];
    node.clientHeight = 40;
    node.textHeight = 1060;
    action.update({ ...opts, fromTop: false });
    node.scrollTo(1000);
    const read = node.children[46]!;
    node.children.shift()!.isConnected = false;
    node.children.push(line(20));
    node.textHeight = 980;
    mutate();
    expect(node.scrollTop).toBe(900);
    expect(read.getBoundingClientRect().top).toBe(20);
    action.destroy();
  });

  it('preserves the first line while the reader is scrolled up, including on completion/resize', () => {
    const { node, action, mutate, resize } = scroller();
    node.scrollTo(0);
    node.textHeight += 50;
    mutate();
    node.footerHeight = 100;
    mutate();
    node.clientHeight += 26;
    resize();
    expect(node.scrollTop).toBe(0);
    action.destroy();
  });

  it('lets the reader scroll or jump into the footer and keeps their place when Copy changes', () => {
    const { node, action, mutate } = scroller();
    node.footerHeight = 100;
    mutate();
    node.dispatchEvent(new Event('lowk-jump'));
    expect(node.scrollTop).toBe(400);
    mutate();
    expect(node.scrollTop).toBe(400);
    node.scrollTo(350);
    mutate();
    expect(node.scrollTop).toBe(350);
    action.destroy();
  });

  it('re-pins at the text end, and keeps the text end visible when the viewport grows', () => {
    const { node, action, mutate, resize } = scroller();
    node.scrollTo(0);
    node.scrollTo(300);
    node.textHeight += 50;
    mutate();
    expect(node.scrollTop).toBe(350);
    node.clientHeight += 26;
    node.footerHeight = 100;
    resize();
    expect(node.scrollTop).toBe(324);
    action.destroy();
  });

  it('parks a finished long answer at its START on a line boundary and pads the end to whole lines', () => {
    const { node, action, mutate, opts } = scroller();
    expect(node.scrollTop).toBe(300);
    node.footerHeight = 60;
    node.clientHeight = 126;
    action.update({ ...opts, done: true });
    mutate();
    expect(node.scrollTop).toBe(0);
    expect((node.scrollHeight - node.clientHeight) % 25).toBe(0);
    action.destroy();
  });

  it('keeps the position when the reader scrolled by hand while the answer was streaming', () => {
    const { node, action, mutate, opts } = scroller();
    node.scrollTo(120);
    node.footerHeight = 60;
    action.update({ ...opts, done: true });
    mutate();
    expect(node.scrollTop).toBe(120);
    action.destroy();
  });

  it('a short answer whose footer overflows still starts at its first line', () => {
    const { node, action, mutate, opts } = scroller();
    node.textHeight = 60;
    node.clientHeight = 100;
    node.footerHeight = 50;
    action.update({ ...opts, done: true });
    mutate();
    expect(node.scrollTop).toBe(0);
    expect(node.scrollHeight - node.clientHeight).toBe(25);
    action.destroy();
  });

  it('Copy -> Copied after the answer is parked does not move it again', () => {
    const { node, action, mutate, opts } = scroller();
    node.footerHeight = 60;
    action.update({ ...opts, done: true });
    mutate();
    node.scrollTo(75);
    mutate();
    expect(node.scrollTop).toBe(75);
    action.destroy();
  });

  it('from the top: a growing answer never moves by itself, and the next one starts at the top too', () => {
    const { node, action, mutate, opts } = scroller(true);
    expect(node.scrollTop).toBe(0);
    node.textHeight += 200;
    mutate();
    expect(node.scrollTop).toBe(0);
    action.update({ ...opts, done: true });
    mutate();
    expect(node.scrollTop).toBe(0);
    node.scrollTo(200);
    action.update({ ...opts, epoch: 2 });
    expect(node.scrollTop).toBe(0);
    node.dispatchEvent(new Event('scroll'));
    node.textHeight += 200;
    mutate();
    expect(node.scrollTop).toBe(0);
    action.destroy();
  });

  it('from the top: scrolling to the end or pressing more follows the text again', () => {
    const { node, action, mutate } = scroller(true);
    node.dispatchEvent(new Event('lowk-jump'));
    node.textHeight += 50;
    mutate();
    expect(node.scrollTop).toBe(350);
    action.destroy();
  });
});
