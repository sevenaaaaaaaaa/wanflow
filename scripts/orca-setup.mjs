import { createHash } from 'node:crypto';
import { existsSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { platform, arch } from 'node:os';
import { join, resolve } from 'node:path';

const wtPath = resolve(process.env.ORCA_WORKTREE_PATH || process.cwd());
const hash = createHash('sha256').update(wtPath.toLowerCase()).digest();
const offset = hash.readUInt16BE(0) % 500;

writeFileSync(
  join(wtPath, '.env.worktree'),
  [
    `PORT=${3000 + offset}`,
    `API_PORT=${8000 + offset}`,
    `WORKER_PORT=${9000 + offset}`,
    `HOST_OS=${platform()}`,
    `HOST_ARCH=${arch()}`,
  ].join('\n') + '\n',
  'utf8',
);

if (!existsSync(join(wtPath, '.env'))) {
  console.log('[orca-setup] 无 .env（如本机需要环境变量再配置 .worktreeinclude）');
}

const probes = [
  ['node', ['-v']],
  ['npm', ['-v']],
  ['pnpm', ['-v']],
  ['cargo', ['--version']],
  ['sccache', ['--version']],
  ...(platform() === 'darwin' ? [['xcodebuild', ['-version']]] : []),
];

const available = probes
  .filter(([cmd, args]) => {
    const res = spawnSync(cmd, args, {
      stdio: 'ignore',
      shell: platform() === 'win32',
    });
    return res.status === 0;
  })
  .map(([cmd]) => cmd);

console.log(`[orca-setup] wanflow ready (${platform()}/${arch()}), ports +${offset}`);
console.log(`[orca-setup] toolchains: ${available.join(', ') || 'none detected'}`);
console.log('[orca-setup] 前端 Vite 与 sync-server 优先读取 .env.worktree 端口；src-tauri/target 与 node_modules 保持各自独立。');
