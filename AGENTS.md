# AGENTS.md —— 项目约定（所有 agent 通用）

> 任何 agent 接手本仓库，先读本文件，再读 `STATE.md`。
> Claude Code 读的是同内容的 `CLAUDE.md`（软链到本文件）。

## 这个项目是什么

**WanFlow** —— 本地优先的「家庭照片/视频整理台」，面向宝妈宝爸。多源导入 → 自动去废 → 时间修正 → 人工精挑 → 输出精选集（可直接做相册/成片）。
桌面端：Tauri 2 + Vue 3 + Rust，当前 `v0.1.0` 开发中。产品目标见 `BLUEPRINT.md`（v0.3 蓝图），技术调研见 `RESEARCH.md`。

**第一原则：原图一个字节都不许动。** 分析、标签、评分、时间修正全部存在旁车数据库里；任何自动动作必须能 dry-run 预览、能撤销。

## 技术栈与命令

| 事项 | 值 |
|---|---|
| 前端 | Vue 3 + TypeScript + Vite（`src/`，1963 行） |
| 桌面壳 | Tauri 2（`src-tauri/`，Rust 4198 行） |
| 包管理 | **npm**（仓库是 `package-lock.json`，不要用 pnpm/yarn） |
| 安装依赖 | `npm install` |
| 只起前端 | `npm run dev`（vite，浏览器里看界面） |
| 起完整应用 | `npm run tauri dev`（改 Rust 必须用这个） |
| 前端构建 | `npm run build` |
| 打包安装包 | `npm run tauri build` |
| 测试 | **无**（没有 test 脚本，也没有测试目录 —— 这是当前最大缺口） |
| 类型检查 | `npm run typecheck`（`vue-tsc --noEmit`） |
| 格式化 / Lint | `npm run lint`（ESLint）、`npm run format` / `format:check`（Prettier）、`npm run fmt:rust` / `fmt:rust:check`（`src-tauri/rustfmt.toml`） |

**以上命令以本表为准。** 表里没有的，先问，不要自己发明（尤其不要 `pnpm install`，装出来的 electron/tauri 依赖版本可能对不上）。

## 设计规范（强制，做任何界面之前先读）

**当前口径（v0.2 起）：`design-system/wanflow/MASTER.md`（设计系统）+ `src/tokens.css`（令牌：暖纸底 / 中性石墨 / calm teal）。**
`docs/DESIGN.md` 与 `assets/tokens.css` 是 10 月旧视觉体系（OpenFlow v6）的存档，仅作参考，不再是口径。

四条不可协商：

1. **颜色只从 token 来。** 新代码零 hex、零 rgb、零 Tailwind 类；派生用 `color-mix(in oklab, …)`。存量违例（Arena.vue / DupPanel.vue / SmartPanel.vue / EmptyState.vue 少量硬编码色）属 v0.2.1 遗留，待专项清理；**新改动不得新增**。
2. **图标只有一种**：走 `src/components/Icon.vue`（16×16 viewBox、stroke 1.6、`currentColor` 线框图标，缺什么往里补）。**不直出 emoji**。
3. **三档降档**：≤1080 / ≤860 / ≤640，亮暗两套各看一遍。
4. **零件不自造**：先在 `design-system/wanflow/MASTER.md` 里找；找不到才新增，且先留在页面样式里。

提交前自检（本次改动零违例才算过）：

```bash
git diff --name-only | grep '\.vue$' | xargs grep -nE '#[0-9a-fA-F]{3,8}\b|\brgba?\(' 2>/dev/null || echo "✓ 本次改动无硬编码颜色"
```

## 目录禁忌

| 路径 | 规则 |
|---|---|
| `src-tauri/target/`、`node_modules/`、`dist/` | 构建产物，不改、不提交（`target/` 已占 15G，绝不要提交或打包进去） |
| 用户导入的照片/视频目录 | **只读**。原图非破坏是本项目第一原则，任何代码路径都不得写入源文件 |
| `BLUEPRINT.md` `RESEARCH.md` | 只追加，不改写历史结论 |

## 改动的三条铁规

1. **先读后改。** 改任何文件前，先把相关文件（含调用方）读一遍，说清影响面再动手。
2. **先给回滚。** 每轮改动必须同时给出撤销方式（`git revert <sha>` 或具体命令）。
3. **不许静默扩大范围。** 只改我点名的地方；发现顺带该改的，先报告，等我确认。

## 验收口径

- 每个改动都要能回答：**改了什么 / 为什么 / 怎么验证 / 怎么退回去**。
- 验证不许说"应该可以"，要给命令和输出。
- 数字（性能、体积、数量）必须标来源或测量方式。

## 提交规范

```
<type>: <一句话> 
```
`type` ∈ `feat` `fix` `chore` `docs` `refactor` `perf` `test`。一次提交只做一件事。

## 多 agent 并行规矩（本项目实测会被 Codex / Claude Code / DSH 同时改）

1. **动手前先看 `git status`。** 有别人的未提交改动，只改你自己负责的文件，别碰他们的。
2. **永久禁止 `git add -A` / `git commit -a`。** 只 `git add <你自己改的文件>`。否则会把别人写了一半的代码卷进你的提交。
3. **提交前 `git diff --stat` 再看一眼**：出现不是你改的文件，停下来问。
4. **开工先读 `STATE.md` 的「进行中」**，收工更新它 + 在 `HANDOFF.md` 追加一段。
5. 两个人改同一文件时，后动手的那个等前面提交完再改；不要各自改一半然后互相覆盖。

## 禁区

- 不提交任何密钥、证书、`.env`。
- 不执行 `git push --force`、不 `rm -rf` 未确认的目录。
- 改动生产配置前，先在 `STATE.md` 记一条，并留回滚命令。
