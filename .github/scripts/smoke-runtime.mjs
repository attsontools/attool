import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const target = process.argv[2];
if (!target) throw new Error('target triple is required');

const manifest = JSON.parse(readFileSync('src-tauri/runtime-manifest.json', 'utf8'));
const root = resolve('src-tauri/binaries/runtime', target);
const windows = target.includes('windows');
const quickjs = resolve(root, 'quickjs/bin', windows ? 'qjs.exe' : 'qjs');

const quickJsResult = spawnSync(quickjs, ['--help'], { encoding: 'utf8' });
const quickJsOutput = `${quickJsResult.stdout || ''}\n${quickJsResult.stderr || ''}`;
if (!quickJsOutput.includes(`QuickJS-ng version ${manifest.quickJs.version}`)) {
  throw new Error(`QuickJS-ng ${manifest.quickJs.version} smoke test failed: ${quickJsOutput.trim()}`);
}
assertCommand(quickjs, ['-e', "console.log('ATTOOL_QJS_OK')"], 'ATTOOL_QJS_OK');

console.log(`Bundled runtime smoke test passed: ${target}`);

function assertCommand(program, args, expected, env = process.env) {
  const result = spawnSync(program, args, { encoding: 'utf8', env });
  const output = `${result.stdout || ''}\n${result.stderr || ''}`;
  if (result.status !== 0 || (expected !== undefined && !output.includes(expected))) {
    throw new Error(`${program} ${args.join(' ')} failed or omitted ${expected}: ${output.trim()}`);
  }
  return output;
}
