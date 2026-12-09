import { plainAnswer } from './cite';

export { plainAnswer };

export async function copyPlainAnswer(text: string): Promise<void> {
  await navigator.clipboard.writeText(plainAnswer(text));
}
