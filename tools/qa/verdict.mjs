export const NOT_CHECKED = 3;

export const verdictOf = (ok) => (ok === null ? 'NOT CHECKED' : ok ? 'PASS' : 'FAIL');

export const exitCode = (oks) => (oks.includes(false) ? 1 : !oks.length || oks.includes(null) ? NOT_CHECKED : 0);

export const notCheckedList = (names, ran) => {
  if (!ran) return 'not checked:\n  - nothing was checked at all';
  return names.length ? ['not checked:', ...names.map((n) => `  - ${n}`)].join('\n') : '';
};

export const echoMeasured = (meLines, systemBigrams, noMic) => (noMic ? null : meLines > 0 && systemBigrams > 0);
