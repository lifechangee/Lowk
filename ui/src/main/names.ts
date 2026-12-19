import { tm } from './i18n';
import type { MouseNames } from './binds';

export function mouseNames(): MouseNames {
  return {
    middle: tm('m.mouse.middle'),
    back: tm('m.mouse.back'),
    forward: tm('m.mouse.forward'),
    other: (n) => tm('m.mouse.btn', { n }),
  };
}
