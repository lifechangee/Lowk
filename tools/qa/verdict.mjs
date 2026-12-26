export const NOT_CHECKED = 3;

export const verdictOf = (ok) => (ok === null ? 'NOT CHECKED' : ok ? 'PASS' : 'FAIL');

export const exitCode = (oks) => (oks.includes(false) ? 1 : !oks.length || oks.includes(null) ? NOT_CHECKED : 0);

export const notCheckedList = (names, ran) => {
  if (!ran) return 'not checked:\n  - nothing was checked at all';
  return names.length ? ['not checked:', ...names.map((n) => `  - ${n}`)].join('\n') : '';
};

export const echoMeasured = (meLines, systemBigrams, noMic) => (noMic ? null : meLines > 0 && systemBigrams > 0);

export const permissionVerdicts = (log) => {
  const line = /startup: permissions (microphone=\w+ system_audio=\w+ screen_recording=\w+ input_monitoring=\w+ accessibility=\w+)/.exec(log)?.[1];
  return line?.split(' ').map((pair) => {
    const [kind, state] = pair.split('=');
    const unknowable = state === 'NotApplicable' || (kind === 'system_audio' && state === 'Unknown');
    return { kind, state, verdict: state === 'Granted' ? 'PASS' : unknowable ? 'INFO' : 'NEEDS-GRANT' };
  });
};

export const workerVersionOk = (stdout, bundleVersion) => bundleVersion !== '' && stdout.trim() === `lowk-stt-worker ${bundleVersion}`;

export function savedCallProblem(md, heard) {
  const head = /^---\n([\s\S]*?)\n---\n/.exec(md)?.[1];
  if (!head) return 'no closed frontmatter';
  if (!/^type: call$/m.test(head)) return 'not a call file';
  for (const key of ['id', 'started', 'ended']) if (!new RegExp(`^${key}: .*[^"\\s]`, 'm').test(head)) return `no ${key}`;
  if (!/^duration_s: \d+$/m.test(head)) return 'no duration_s';
  if (!md.includes('\n## Transcript\n')) return 'no transcript section';
  if (!md.endsWith('\n')) return 'the file is cut: no final newline';
  if (!heard.length) return 'nothing was heard before leaving, so nothing could be lost';
  const lost = heard.filter((text) => !md.includes(text.trim()));
  return lost.length ? `lost ${lost.length} of ${heard.length} heard lines, first: ${lost[0].slice(0, 60)}` : null;
}
