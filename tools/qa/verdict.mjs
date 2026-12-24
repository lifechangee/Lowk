export const verdictOf = (ok) => (ok === null ? 'NOT CHECKED' : ok ? 'PASS' : 'FAIL');

export const exitCode = (oks, ci) => (!oks.length || oks.includes(false) || (ci && oks.includes(null)) ? 1 : 0);

export const echoMeasured = (meLines, systemBigrams, noMic) => (noMic ? null : meLines > 0 && systemBigrams > 0);
