const WORD = /[\p{L}]+/gu;
const KEY_LEN = 4;

export function words(text: string): string[] {
  return (text.toLowerCase().replaceAll('ё', 'е').match(WORD) ?? []).filter((w) => w.length >= KEY_LEN);
}

function same(a: string, b: string): boolean {
  const need = Math.max(KEY_LEN, Math.ceil(Math.max(a.length, b.length) * 0.65));
  let n = 0;
  while (n < a.length && a[n] === b[n]) n++;
  return n >= need || a === b;
}

function heardAt(sentence: string[], heard: string[], from: number): number | null {
  let hit = 0;
  let end = from;
  let tail = false;
  sentence.forEach((w, k) => {
    const at = heard.findIndex((h, i) => i >= from && same(w, h));
    if (at < 0) return;
    hit++;
    end = Math.max(end, at + 1);
    if (k >= sentence.length - 2) tail = true;
  });
  const share = hit / sentence.length;
  return hit >= Math.min(2, sentence.length) && share >= 0.5 && (tail || share >= 0.75) ? end : null;
}

export interface Reading {
  said: number;
  used: number;
}

export function readOn(state: Reading, sentences: readonly string[], heard: string[]): Reading {
  let { said, used } = state;
  used = Math.min(used, heard.length);
  for (;;) {
    let next: Reading | null = null;
    let tried = 0;
    for (let j = said + 1; j < sentences.length && tried < 2; j++) {
      const keys = words(sentences[j]!);
      if (!keys.length) continue;
      tried++;
      const end = heardAt(keys, heard, used);
      if (end !== null) {
        next = { said: j, used: end };
        break;
      }
    }
    if (!next) return { said, used };
    ({ said, used } = next);
  }
}
