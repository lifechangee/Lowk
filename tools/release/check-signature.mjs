import { createHash, createPublicKey, verify } from 'node:crypto';
import { readFileSync } from 'node:fs';

const [file, pubkey, version] = process.argv.slice(2);
const lines = (base64) => Buffer.from(base64.trim(), 'base64').toString('utf8').split(/\r?\n/);
const publicKey = Buffer.from(lines(pubkey)[1], 'base64');
const [, signatureLine, commentLine, globalLine] = lines(readFileSync(`${file}.sig`, 'utf8'));
const signature = Buffer.from(signatureLine, 'base64');
const comment = commentLine.replace(/^trusted comment: /, '');
const ed25519 = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), publicKey.subarray(10)]), format: 'der', type: 'spki' });
const signed = signature.subarray(10);

const problem =
  (!signature.subarray(2, 10).equals(publicKey.subarray(2, 10)) && 'signed with a different key') ||
  (!verify(null, createHash('blake2b512').update(readFileSync(file)).digest(), ed25519, signed) && 'the signature does not match the file') ||
  (!verify(null, Buffer.concat([signed, Buffer.from(comment)]), ed25519, Buffer.from(globalLine, 'base64')) && 'the trusted comment was altered') ||
  (!comment.split('\t').includes(`version:${version}`) && `the signature is not bound to version ${version}: ${comment}`);

if (problem) {
  console.error(`check-signature: ${file}: ${problem}`);
  process.exit(1);
}
console.log(`check-signature: ok ${file} (${comment.split('\t').join(' ')})`);
