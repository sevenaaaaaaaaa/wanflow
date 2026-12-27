# STATE.md —— 当前状态（每轮开工先读这个）

> 规则：只写"现在的真实情况"，不写历史。历史进 `HANDOFF.md`。
> 每次收工前更新三处：版本、进行中、下一步。旧内容删掉，不要堆积。

**最后更新**：2026-12-27 · 更新人：Claude Code · 设备：开发机（macOS）

## 一句话现状

**v0.4.0（2026-12-27 已发版）**：把移动端基础支持与跨设备同步/协作一起发布。GitHub Release `v0.4.0`（Latest）挂载：macOS `WanFlow_0.4.0_aarch64.dmg`（21,392,603 B，sha256 `e7bd5d09959c48d87d8ee45bc1b35d6fa9c18acddb4a9ec92362e258c5f7a5d8`）、Android `WanFlow_0.4.0_arm64.apk`（64,113,973 B，debug keystore 签名，sha256 `b73a4f2ce50a4ecb799e6c40195d2234bf2b28dec9b55ff481a1649fbd73ea41`）、iOS `WanFlow_0.4.0_unsigned.ipa`（15,956,752 B，未签名，sha256 `91a65a72738a6b1735963b5e743f4491616d186b10db85a99cab6bdd0ffcfd`），Windows `WanFlow_0.4.0_x64-setup.exe`（11,084,987 B）与 `WanFlow_0.4.0_x64_en-US.msi`（25,206,784 B）由 `release-windows.yml` 在 windows-latest 构建并上传成功（run `52058152009`）。IPA/APK 与 `WanFlow-0.4.0.sha256` 已复制到 iCloud Drive 根目录；本机 `/Applications/WanFlow.app` 已更新并启动为 **0.4.0**（旧 0.2.9 备份 `/tmp/WanFlow-backup-0.2.9.app`）；`main` 在 tag 之后另有一条仅测试用的 Windows 测试桩阻塞模式修复 `1275784`（不改变发布二进制）。1.0 之前不启用每日 nightly 预发布（当前无 nightly workflow）。同步/移动端细节见下两段与 `docs/同步与协作.md`。

**跨设备同步与协作（v0.4.0 已发版）**：新增三种承载方式——网盘/NAS 同步目录、WebDAV（NAS / Alist / Nextcloud）、自托管云服务（`sync-server/`，零依赖 Node + Docker + Bearer Token）；各端（macOS / Windows / iOS / Android）共用同一套操作日志：只同步取舍、星级、时间修正、标签、精选集、手工项目与可移植智能项目，**原图不上传、不改写**；媒体身份用 `content_hash`，每设备只写自己的 `devices/<uid>.json`，按 `(ts, lamport, device, op_id)` 确定性 LWW 合并，删除走墓碑；本机用快照 diff 自动捕获本地修改并写回既有旁车事件表（`actions(kind='sync')` 只读、不进入本机撤销栈，历史抽屉带来源称呼）；新增 `sync_status/sync_configure/sync_now/sync_disconnect` 命令与顶栏/命令面板/空库欢迎页「跨设备同步与协作」弹窗（三方式配置、空间 ID 复制、设备列表、上次结果、亮暗与移动端底部弹层）。Rust 全量 **130 passed / 0 failed / 2 ignored**（含 7 条 sync 测试：目录、WebDAV/云服务 HTTP 桩、冲突收敛、清除与移除、时间、只读撤销），`sync-server` Node 3 条测试通过；Android 模拟器已连本机 Node 云服务完成配置→首次同步→拉取第二设备星级/标签→历史只读与亮暗主题验证；iOS 已构建未签名 IPA（未签名/未真机安装）。文档见 `docs/同步与协作.md`。

**移动端基础支持（iOS / Android，v0.4.0 已发版）**：补齐 Tauri 移动端工程与入口（`src-tauri/gen/apple`、`src-tauri/gen/android`），数据/缓存落到 `app_data_dir()`；手机相册经系统选择器多选后复制进应用私有 `mobile_inbox/<批次>/`，以 `mobile` 来源入池（原片不动、保留拍摄时间、重复副本可折叠）；前端完成移动端顶栏/底部动作栏/底部弹层/安全区/触控按钮/灯箱关闭/视频占位，Android 支持系统栏明暗与返回键（关浮层→网格回故事线→退出），桌面专用入口（导出目录/整库包/本地 ONNX/桌面更新包）在手机端给出明确提示。Android 模拟器已端到端验证导入/网格/故事线/灯箱/暗色/返回键；iOS 模拟器已构建并验证首页渲染，系统相册选择器尚未人工点测。

**v0.2.9（2026-12-19 已发版）**：在 v0.2.8 之上发布 6 项功能/工程提交——工程护栏（`vue-tsc` + ESLint + Prettier + `rustfmt.toml` 并入 CI，顺手修掉 2 处静默前端真 bug）；标签 v1.1（缩略图标签 chip + 网格常驻标签筛选条）；批量移出精选集 + 按精选集视图浏览（`ListQuery.album_id` + `AlbumModal` 移出 + Dock「移出本册」+ `SmartPanel` 跳转网格）；`.wanpack --with-media` 二期（64 KB 流式 store-only ZIP 读写 + 原片打包/解包 SHA256 校验 + 恢复 dry-run）；M4 本地 ONNX 美学质量模型（`quality_onnx.rs` 兼容 NIMA 10 档分布与 MUSIQ 单标量，自适应 NCHW/NHWC，一键下载/本地 `.onnx` 导入，未装时自动回退纯 CV）；P2 体验打磨（去 `dry-run` 清晰度术语、故事线常驻导入入口、精选册点开整页与单张移出）。`cargo test` **96 passed / 0 failed / 2 ignored**；`npm run typecheck` / `npm run lint` / `npm run build` 全绿。安装包 `WanFlow_0.2.9_aarch64.dmg` 20,681,919 B（19.72 MiB），sha256 `f6c56933d90411a737346137daabddaddc01e5623bbd0c11288da0ae8e5ecb73`，GitHub Release Latest 已上传；本机 `/Applications/WanFlow.app` 已更新为 0.2.9（旧 0.2.3 备份 `/tmp/WanFlow-backup-0.2.3.app`）。

**v0.3.1（2026-12-19 已发版）**：统一素材池第一步落地——`docs/PLAN-v0.3.1-asset-pool.md` 设计稿 + 1A 数据模型与迁移（`6168b1e`）+ 1B SourceProvider 收口（`007a4b1`，已真机冒烟）+ 1C 副本折叠/来源面板（`c41c258`）；第 2 步首片人物/来源/设备筛选与多设备管理（`5199b6f`）；第 2 批项目/智能项目（`cb4c2ce`）；第 3 批按设备时钟偏移批量校时（`7ee2eb9`）；第 4 批照片元数据详情 + 图库收藏筛选（`9d74726`）；第 5 批图库相簿/关键词/人物 facets 筛选（`19a5b7d`）。发布前补齐 macOS/Windows 兼容：模型缓存按平台目录、Windows 路径分隔符、更新检查按系统匹配 `.dmg`/`.exe`/`.msi`、照片图库页在非 macOS 明确提示。`cargo test` **120 passed / 0 failed / 2 ignored**；`typecheck` / `lint` / `build` 通过。macOS dmg `WanFlow_0.3.1_aarch64.dmg` 20,784,901 B（19.82 MiB），sha256 `e8484818beaee9f376a967373dbb9e45e371c765f29533396fb700a7a04ff02d`；Windows `.exe`/`.msi` 由 `.github/workflows/release-windows.yml` 在 windows-latest 构建后上传 Release。

**v0.2.8（2026-11-23）· 可用性清理第三波**：智能面板结果可直接「加入选区」（语义搜索 / 智能精选 / 对话选片 / 精选集详情四处）；历史抽屉逐条撤销（新增 `undo_to`：点哪条撤到哪条之前，点已撤销的重做到那条），并修掉「智能初筛」撤销后建议不回 pending 的真 bug；网格 Shift+方向键 / Shift+点击 / Esc 改成区间替换（能缩能清），补 `role=listbox` + `aria-activedescendant`，P/X/U/星级有选区时作用于整个选区。`cargo test` 88 passed / 0 failed / 2 ignored；dmg `WanFlow_0.2.8_aarch64.dmg` 17.17 MiB。

**v0.2.7（2026-11-23）· 收尾五项**：导入写入失败单独计数（回执写「N 张没能入库」，不再冒充未变化）；导出清单写失败/被改坏会提示（避免重复复制）；Esc 补齐整库包与家人面板；搜索结果可点开看大图；旧库备份只留最近 3 份、孤立缩略图（>24h 且无引用）自动清理。`cargo test` 85 passed / 0 failed / 2 ignored。

**v0.2.6（2026-11-23）· P1 四项**：时间口径统一（库内=钟面时间按 UTC 编码；显示/分组/历史/导出文件名/写回 EXIF 全按 UTC 还原，mtime 兜底也改成钟面编码）；危险按钮分两档（`danger` 不可撤销=浅红底+描边，`negative` 可撤销=只换文字色）；网格/命令面板/顶栏补读屏语义，焦点环改实色；智能面板改用自身 `clip://progress`，不再借用全局扫描状态；SmartPanel 历史硬编码颜色清零。`cargo test` 80 passed / 0 failed / 2 ignored。

**v0.2.5（2026-11-23）· P0 六项**：长任务可停止（扫描 64 张 / 分析 50 张的块边界，已处理部分保留）；打包/恢复移出主线程并报阶段；重新打包不再预删旧包（先写 partial 再原子替换）；换库备份保留 WAL（最近提交不丢）；数据库打不开时弹可读说明而不是闪退；导出视频改流式复制（不再整文件读内存）。`cargo test` 80 passed / 0 failed / 2 ignored。

**v0.2.4（2026-11-23）· 可用性第一波**：不加新功能，专修「做完看不见、出错看不懂、危险动作没拦」——导入/分析完成回执与真实进度卡、9 个组件统一「人话错误」（`src/errors.ts`）、危险动作二次确认（移除家人 / 解除来源 / 删除精选集）、亮色下缩略图按钮不可见的对比度硬伤、故事线重试失效、读库失败伪装成空库、分析连点报错、空结果无出路；后端给扫描/分析加 `catch_unwind` 兜底（panic 不再让 `running` 永远为真）。复盘与后续 P0/P1/P2 见 `docs/PLAN-usability-v0.2.4.md`。

上一版 v0.2.3（2026-11-09：间距全部改走 token，292 处、零观感；本地 `/Applications/WanFlow.app` 已换成 0.2.3；dmg `WanFlow_0.2.3_aarch64.dmg` 17.97 MiB、sha256 `def3a566…`；tag v0.2.3 + GitHub Release Latest + main 上 CI 绿）。上一版 v0.2.2（2026-11-09：审计整改 Top1-3 + 进度提示图标；Release 提供 arm64 dmg，未签名/未公证）。更早 v0.2.1（2026-11-07：暖纸 + 青的视觉、浅色默认；修了欢迎页版本号写死）。**从导入到交付的闭环已打通**：导入（文件夹 / 照片图库 / WebDAV）→ 扫描 → 质量分析 → 去重与连拍分组 → 初筛建议 → 人工决策 → 智能精选 / 语义搜索 → **精选集导出**（dry-run 预览 + 副本导出，支持目录结构、命名模板、剥离 EXIF、改写时间、导出清单幂等）。
规模：Rust `src-tauri/src` 7366 行 / 前端 `src` 7473 行；**45 个 Tauri 命令**；`cargo test` **62 个测试全绿**（另有 `tests/scene_calibration.rs` 手工校准工具，默认 ignored）；`npm run build` 通过。
交互：**故事线三种成页——按天 / 按事件（边界 = 6h 间隔，设备不参与）/ 按场景**（场景键读 `media.scene_group`；没有索引时回退事件并提示，左栏有「重建场景」入口；真实库已建索引：30/30 张有向量、30 场——这 30 张彼此无关，每张一场）+ 定量显影 + Litmus 风格 token（`src/tokens.css`）+ 键盘优先挑图 + ⌘K 命令面板 + 浮动 Dock 动作栏 + 明暗双主题。视觉已去特效：**单张纸**、无快门白闪 / 整页飞行 / 旋转堆叠；浏览器演示库改用摄影感样片（仅 DEV，生产构建 tree-shake）。2026-11-06 又按微件视觉规范做了一轮**扁平化**（`52ac1c5`）：去掉投影 / 毛玻璃 / 背景辉光 / 相纸颗粒与显影白闪，字重只留 400 与 500，最小字号 11px，边框统一 0.5px；浮层改不透明表面色。同日晚些时候按 `ui-ux-pro-max` 生成了设计系统并落盘 `design-system/wanflow/MASTER.md`（Organic Biophilic：sage neutral + calm teal），`src/tokens.css` 换成暖纸底 / 中性石墨 / 单一青强调，投影只回给浮层（弹窗、命令面板、抽屉、灯箱、Dock、相纸、引导卡），两套主题按同一色板对齐。2026-11-07 把浅色设为默认（首帧定主题，不闪深色），版本升 0.2.0 并发版。
入口与引导：空状态**可直接玩一页**（改张数/显影/再玩一次），两个导入入口直接落到对应 tab；顶栏只保留一个动作入口「**继续整理 N 张**」；首次运行自动开 **4 步跟随式引导**（做一步自动前进，`?` 重放，Esc/先不看写 localStorage）。
跨设备同步/协作已按操作日志 + LWW 落地（v0.4.0 已发版，见 `docs/同步与协作.md`）；本地加密库**尚未开始**；`.wanpack` 整库打包的**引擎已落地**（见下），UI 与 `--with-media` 二期未做。

## 进行中

| 事项 | 状态 | 卡在哪 | 谁在做 |
|---|---|---|---|
| 跨设备同步与协作（v0.4.0 已发版） | 目录 / WebDAV / 自托管云服务三种承载 + 操作日志确定性合并 + 同步记录只读 + 三端共用；Rust 7 条 sync 测试、Node 协议测试、Android 模拟器端到端通过 | 真实两台设备 + 真实网盘/NAS/WebDAV 传输验收；iOS 构建未重跑；手动同步（无后台监听）；无端到端加密/每用户权限；共享空间仅一个活动空间；含人物/设备筛选的智能项目不同步 | Claude Code（2026-12-19） |
| 移动端基础支持（iOS / Android，v0.4.0 已发版） | 原生工程 + 手机相册导入 + 移动端布局/手势/暗色状态栏/返回键已实现；Android 模拟器端到端通过，iOS 模拟器构建与首页渲染通过 | iOS 真机验证签名/发布与 PHPicker 交互；Android 真机验证系统相册选择器与返回键；Android Photo Picker 只暴露别名文件名（后缀保留、拍摄时间已保留）；iOS 暗色切换暂隐藏（缺状态栏样式桥接） | Claude Code（2026-12-19） |
| v0.3.1 统一素材池（Asset/Carrier/Source/Device/Batch） | **已发版**：1A/1B/1C + 第 2 步首片 + 第 2–5 批全部合入（`6168b1e`、`007a4b1`、`c41c258`、`5199b6f`、`cb4c2ce`、`7ee2eb9`、`9d74726`、`19a5b7d`）；Windows 兼容修正与发布工作流已加 | 真机验收第 2–5 批与 Windows 安装包；跨副本决策/标签/相册合并需单列 dry-run 方案；下一步 WebDAV/NAS 远端引用式或时间证据诊断 | Claude Code（2026-12-19） |
| 故事线视图 | 0072d5a 基础版 + de37a90 去特效版，等用户试用反馈 | 需要 `npm run tauri dev` 真实库手测；演示样片仍是 SVG 生成，真实照片下才能判断 | DSH / lead |
| 入口与上手引导 | 3ab32be 已提交，等用户试用反馈 | 首次运行 tour 在真实库（无 `?empty`）下是否还会被已有 localStorage 跳过 | DSH / lead |
| 故事线视觉语言 | d5e19d2 相纸/暗房版已提交，等用户试用 | 截图用的是 DEV SVG 样片；真实照片下纸面白平衡、照片密度、颗粒强度还要再校 | DSH / lead |
| 场景聚类 | 引擎 a056b65 + UI 2893e41 已提交；真实库已下 CLIP 模型并嵌入 30/30、重建 30 场（二次 rebuild `changed=0`）；校准工具 21f4bb9 | 真实库 30 张是彼此无关的风景照，**没有同场景多拍**，跨设备合并率只能用代理变体测（0.82 时 85.6%、误并 0）；需要真实家庭照片定稿 | DSH / lead |
| 视觉扁平化 | 52ac1c5 已提交（`npm run build` 通过 + 浏览器截图核对），等用户试用 | 需 `npm run tauri dev` 在真实照片下看三处：相纸白平衡、悬浮层分界、11px 小字 | DSH / lead |
| 设计系统接入 | 已发版 0.2.0：浅色默认 + 暖纸/青；`design-system/wanflow/MASTER.md` 为唯一口径 | 真实照片下看青强调是否太亮、浅色下相纸与底色的分层是否够 | DSH / lead |
| 批量处理 v0.3（入册 / 出册 / 按相册视图） | b9b9653 + aed14d5：`ListQuery.album_id` + 网格常驻精选集筛选条 + `AlbumModal` 批量加入/移出 + Dock「移出本册」+ `SmartPanel` 跳转网格浏览 | 真机点一遍（`npm run tauri dev`） | Antigravity（2026-12-02） |
| 家人 / 人脸 / AI 功能线（恢复合并） | 已合并到 v0.2.1 基线（3346fd4 快照 → a743b26 合并）；cargo test 54 绿、npm run build 通过；顶栏「家人」入口 + FamilyPanel 就位 | 需真机 `npm run tauri dev` 验收：人脸聚类质量、家人注册/按人筛选、AI 精选（agent_select 走 Ollama）；未发版 | DSH / lead（2026-11-07） |
| 标签（v0.3 属性批量 v1.1） | 引擎 + UI 完整就位：`MediaItem.tags` 批量回填、缩略图左下角标签 chip（点击即筛选）、网格常驻标签筛选条；打/取消标签仍走事件溯源可 ⌘Z 撤销 | 真机 `npm run tauri dev` 验收 | Antigravity（2026-12-02） |
| 应用内检查更新 | 已实现并冒烟：⌘K「帮助 → 检查更新…」+ 欢迎页版本行入口；匿名调 GitHub Release 比对 `__APP_VERSION__`；截图 docs/shots/smoke-update-check.png | 真机验收；随下次发版生效 | DSH / lead（2026-11-07） |
| 视觉审计整改（unslop × landing-page-design） | Top1-3 已完成（903a4fd）：面板 emoji→线框图标 13 处（新增 6 个图标）、非 token 色归位（#fca5a5→--danger-ink、#fff→--on-accent、Arena 旧主题迁移）、动效收敛（删弹簧/弹跳曲线、悬停位移 ≤2px、入场改淡入、--dur-2 对齐 200ms）；`npm run build` 通过 | Top4（间距/字号尺度化）与 Top5（演示样片假照片）未做，需单独排期 | DSH / lead（2026-11-09） |
| 间距 token 化（Top4-A） | ab1e56b：292 处间距声明 → `var(--sp-<px>)`，13 个组件/样式文件；`tokens.css` 间距阶梯改成按像素值命名并补全现有 29 个值；4 处 12.5/13.5px 字号回 `--fs-2/--fs-3`；`var(--sp-*)` 使用 402 次、裸 px 残余 0；**解析 token 后编译产物与改动前逐字符相同（零观感）** | 已随 **0.2.3 发版**；下一轮才是向 4pt 网格收敛（B 案，观感会变）；另有 `.ai-progress` 的硬编码紫 `#a78bfa` 未处理（无对应 token，换色会改观感，待定） | DSH / lead（2026-11-09） |
| v0.2.2 收尾 | 1a7a1d4：进度提示 ⏳ → `Icon time`（FamilyPanel/SmartPanel 各 1 处），package / package-lock / tauri.conf / Cargo 四处置 0.2.2；`npm run build` 1.50s 通过、`src/` 内 ⏳ 残留 0；release 产物 `WanFlow.app` 48M（Info.plist 0.2.2）、dmg 18.0 MiB 校验通过；`/Applications/WanFlow.app` 已替换并启动（2 窗口：主窗 1360×860） | 真机点一遍进度提示外观；**push 分支 / 合并 main / 发 GitHub Release 待授权** | DSH / lead（2026-11-09） |
| .wanpack 整库打包（一期 + 二期 `--with-media`） | f6dceb9：流式 store-only ZIP 读写（64 KB 分块）+ 原片随包打包/解包 SHA256 校验 + 恢复 dry-run + 换库 `wanflow.db.pending`；`WanpackModal.vue` 支持勾选带原片与预览恢复方案 | 真机点一遍带原片打包与解包 | Antigravity（2026-12-02） |
| M4 本地 ONNX 质量模型 | c76a514：`quality_onnx.rs` 接入 NIMA/MUSIQ 本地 ONNX 推理（自适应 NCHW/NHWC，55% ONNX + 45% CV 融合，未装模型自动回退纯 CV）；`SmartPanel` 提供下载/本地 `.onnx` 导入入口 | 真机下载或导入 `.onnx` 后点「质量分析」验证重评效果 | Antigravity（2026-12-02） |
| P2 体验打磨 | 0b50853：去 `dry-run`/清晰度术语、故事线常驻导入入口（左栏/窄屏日签/完成页）、精选册点开整页与单张移出 | 真机点一遍精选册弹窗与移出撤销 | Antigravity（2026-12-02） |
| 可用性第一波（v0.2.4） | 见 docs/PLAN-usability-v0.2.4.md：16 项已修（回执/进度卡/人话错误/确认层/对比度/重试/空态/panic 兜底） | 真机点一遍：导入看回执、分析看百分比、断网导出看中文提示、点「移除家人/解除来源/删除精选集」看确认 | DSH / lead（2026-11-23） |
| P0 六项（v0.2.5） | 可取消 / 打包恢复异步 / partial 原子替换 / WAL 随备份 / 启动失败弹窗 / 导出流式复制；新增 3 条回归测试（取消保留已入库、失败保留旧包、备份含 WAL） | 真机建议：导入大目录中途点「停止」看回执；打包大库时看阶段文案与窗口是否可操作 | DSH / lead（2026-11-23） |
| P1 四项（v0.2.6） | 时间口径 / 危险按钮分级 / 读屏与焦点 / 智能面板进度解耦 | 真机：看故事线日期是否与照片实际拍摄日一致；悬停删除类按钮是否明显；Tab 键走一遍网格；同时导入+建索引看两个进度是否互不串台 | DSH / lead（2026-11-23） |
| 收尾五项（v0.2.7） | scanner failed 计数 / export 清单错误上报 / Esc 栈 / 搜索结果预览 / 备份与缩略图清理 | 真机：导入回执是否单列失败数；导出到只读目录看是否报清单错误；Esc 关整库包弹窗；点搜索结果看大图 | DSH / lead（2026-11-23） |
| 可用性清理第三波（0.2.8，未发版） | 智能面板结果→选区；历史抽屉逐条撤销（新增 `undo_to`，并修掉「智能初筛」建议撤销后不回来的真 bug）；网格 Shift 区间可缩 + listbox/`aria-activedescendant` + P/X/U/星级跟随选区。`cargo test` 88 绿（新增 3 条）、`npm run build` 通过；dmg 已打包 17.17 MiB（未签名/未公证） | 真机：面板点「加入选区」看 Dock 数量；抽屉点中间一条看 ○/● 是否立刻变；网格 Esc 后 Shift+← 能否缩选区；有选区时按 P 是否作用于整个选区 | DSH / lead（2026-11-23） |

## 下一步（按先后顺序）

0. **跨设备同步验收（未发版）**：用两台真实设备（macOS + Android/iOS，或 macOS + Windows）分别走一遍三种方式：① 网盘同步文件夹 ② NAS/WebDAV（群晖/威联通/Alist）③ 本机 `node sync-server/server.mjs`；各做取舍/星级/标签/时间/精选集/项目修改，交替同步看是否收敛、归属是否正确、历史同步记录是否只读。之后按需补后台定时同步与端到端加密。
1. **移动端真机验收（iOS / Android，未发版）**：Android 真机走一遍相册多选导入/重复导入折叠/返回键/暗色系统栏；iOS 在带完整 Simulator 或真机的环境点一遍系统相册多选导入，并补签名/上架配置。之后再做 iOS 暗色状态栏桥接与 Android 相册原文件名（可选）。
2. **试用 v0.2.4 的 5 个变化**：导入一次看回执数量；点分析看百分比是否从 0 递增；断网导出看是否提示中文；点三个危险按钮看是否先弹确认；亮色主题下悬停缩略图看留/弃/星是否清晰。
3. **用真实家庭照片校准场景阈值**：准备一批含「同场景多拍 / 跨设备同一天」的照片 + `labels.csv`，跑 `WF_CALIB_DIR=<目录> cargo test --test scene_calibration -- --ignored --nocapture`；按合并率 ≥80%、误并 ≤10% 选 `min_sim / max_gap / max_span`，再改 `SceneParams` 默认值并重建场景。
4. **试用入口与引导**：`npm run tauri dev` → 首次进入应自动出现 4 步引导；跟着点一天、改张数、按显影，看它是否自动前进；`?` 可重放。再到空库（浏览器 `/?empty`）玩一遍右侧示例页，确认两个导入按钮各自落到正确 tab。
5. **试用故事线**：`npm run tauri dev` → 顶栏「故事线」/⌘1 → 方向键换天、1–6 改张数、Enter 显影、⌘Z 撤销；确认「精选册」页码与「已显影 N 天」同步，并看真实照片下纸张/排版是否还「假」。
6. **GUI 手测导出**：`npm run tauri dev` → 选几张 → 顶栏「导出」→ 选目录 → 预览 → 导出，确认进度条、清单文件 `.wanflow-export.json`、重复运行不产生 `_2` 副本。
7. **验收 v0.3.1 安装包**：macOS dmg 与 Windows `.exe`/`.msi` 各装一次；重点点一遍第 2–5 批（项目/校时/详情/图库筛选）与 Windows 模型下载路径。之后继续蓝图 v0.3（本地加密库 / 视觉审计 Top4-B / 演示样片升级）。

## 阻塞 / 需要人决定

| 问题 | 我需要你选什么 | 我的建议 |
|---|---|---|
| 蓝图 v0.3 的功能先做哪个 | 加密 / 打包 / 批量 / 协同 / 动效 | 先「批量处理」，其余按用户反馈排 |
| M4 剩余三项（ONNX 质量模型 / 家人注册 / QQ 空间 API）优先级 | 三项里挑一项 | 先补 ONNX 质量模型（纯本地、离线可用） |
| 场景阈值校准缺真实样本 | 指定一个家庭照片目录，或授权我读 Photos 图库导出样本（3–5 天，含同场景多拍） | 先给 3 天即可看出 0.82/90min 是否偏严 |

## 当前环境的坑（换机器/换 agent 必看）

- **用 npm，不用 pnpm**：仓库只有 `package-lock.json`，混用会让 tauri 依赖版本漂移。
- **`npm run tauri build` 的 dmg 步骤会挂死**：`bundle_dmg.sh` 用 osascript 让 Finder 排版窗口，无 GUI 自动化权限时永久卡在「Running bundle_dmg.sh」（本次卡 70s+ 无增长）。此时 `.app` 已生成，直接 `hdiutil create -volname WanFlow -srcfolder src-tauri/target/release/bundle/macos/WanFlow.app -ov -format UDZO <out>.dmg` 出包（18 MiB，无自定义背景排版，可直接发）。
- `src-tauri/target/` 已 15G（编译产物），**永远不要提交、不要打包、不要 `du` 全盘扫**（会很慢）。
- 改 Rust 必须 `npm run tauri dev`，只 `npm run dev` 看不到 Rust 侧改动。
- 原图非破坏：任何「整理」类改动都要先 dry-run 预览，且不得写源文件。导出目录**不能**放在来源目录里（`export.rs` 会拒绝）。
- 前端已接入 `vue-tsc` + `eslint` + `prettier`（`npm run typecheck` / `npm run lint` 已进 CI），Rust 侧已加 `src-tauri/rustfmt.toml`；为避免大规模无意义 diff，存量文件未做全量重排，改哪文件对哪文件执行格式化即可。
- **移动端构建**：Android 需 `JAVA_HOME=/opt/homebrew/opt/openjdk@17 ANDROID_HOME=$HOME/Library/Android/sdk NDK_HOME=$HOME/Library/Android/sdk/ndk/27.0.12077973`，Cargo 用 `$HOME/.cargo/bin` 优先（避免 Homebrew cargo 缺 Rust 目标）；iOS 本机 Xcode SDK 27.3 与模拟器 runtime 26.5 版本不匹配，CLI 校验需临时 `xcrun` shim（见 HANDOFF 2026-12-19 移动端条目），且本机缺 Simulator.app GUI，只能 `simctl` 安装/启动/截图，无法点触 UI。
- **Android 模拟器**：多台设备时命令加 `adb -s emulator-5554`；`-gpu swiftshader_indirect` 在本机会让 WebView 截图出现重复拼贴（DOM 正常），改用 `-gpu host`（可加 `-no-window`）即恢复；`src-tauri/gen/android`、`src-tauri/gen/apple` 只提交源码，`build/`、`Externals/`、`jniLibs/`、`.tauri/`、`.gradle/` 等构建产物不入库。

## 最近三次变更

| 日期 | 做了什么 | 回滚方式 |
|---|---|---|
| 2026-12-27 | `chore`: 发布 v0.4.0（跨设备同步 + 移动端；全平台安装包 + iCloud IPA/APK） | 发新版本修，**不删 tag**；本机旧版备份 `/tmp/WanFlow-backup-0.2.9.app`；iCloud 文件可手动删 |
| 2026-12-27 | `test`: Windows 同步测试桩连接改阻塞模式（仅测试代码）`1275784` | `git revert 1275784` |
| 2026-12-19 | `feat`: 跨设备同步与协作（网盘/NAS 目录、WebDAV、自托管云服务；操作日志 LWW 合并；同步记录只读 + 来源归属；SyncModal/API/文档/Node 服务） | `git revert <本次提交>`；新增表 `sync_meta`/`sync_ops`/`sync_snapshot` 与 `actions.actor`/`albums.sync_uid`/`projects.sync_uid` 为加列，不删原图与既有旁车数据；本地 `sync-server/sync-data` 可手动删 |
| 2026-12-19 | `feat`: 移动端基础支持（iOS/Android 原生工程、手机相册导入入池、移动端布局/手势/暗色状态栏/返回键、桌面专用入口提示） | `git revert <本次提交>`；生成的 `src-tauri/gen/` 一并回退，已安装的移动端调试包需卸载 |
| 2026-12-19 | `chore`: 发布 v0.3.1（统一素材池 + 第 2–5 批 + macOS/Windows 兼容 + Windows 构建工作流） | 发新版本修，**不删 tag** |
| 2026-12-19 | `fix`: 补 macOS/Windows 跨平台兼容（模型缓存目录、照片图库提示、路径分隔符、更新检查安装包匹配） | `git revert <本次提交>` |
| 2026-12-19 | `feat`: 照片图库相簿/关键词/人物筛选（facets + ListQuery + 智能项目 + 网格图库下拉） | `git revert <本次提交>`（无 schema 改动） |
| 2026-12-19 | `feat`: 照片元数据详情（相机/GPS/Photos 收藏/相簿/关键词等）与图库收藏筛选 | `git revert <本次提交>`（无 schema 改动，仅接口新增字段） |
| 2026-12-19 | `feat`: 按设备时钟偏移批量校时（dry-run 预览 + 跳过已有修正 + 可撤销，导入中心「校时」入口） | `git revert <本次提交>`（只新增 `time_overrides`/`actions` 记录，可撤销；`devices.clock_offset_sec` 为既有列） |
| 2026-12-19 | `feat`: 项目/智能项目容器（手工项目 + 保存筛选自动汇总，项目浏览与筛选条） | `git revert <本次提交>`（只删项目表数据，不影响原图/决策；旧库无需迁移） |
| 2026-12-19 | `feat`: 人物/来源/设备筛选与多设备管理（v0.3.1 第 2 步首片）— `5199b6f` | `git revert 5199b6f` |
| 2026-12-19 | `feat`: 资产视图最小可用（v0.3.1 1C）— `c41c258` | `git revert c41c258` |
| 2026-12-02 | `feat`: P2 体验打磨（去术语文案、故事线常驻导入、精选册整页查看与移出）— `0b50853` | `git revert 0b50853` |
| 2026-12-02 | `feat`: 接入本地 ONNX 美学质量模型（NIMA/IQA 离线融合评分与纯 CV 回退）— `c76a514` | `git revert c76a514` |
| 2026-12-02 | `feat`: `.wanpack` 二期支持 `--with-media` 流式打包解包与恢复预览 — `f6dceb9` | `git revert f6dceb9` |
| 2026-12-02 | `feat`: 批量移出精选集与按精选集网格浏览（v0.3 相册闭环）— `aed14d5` | `git revert aed14d5` |
| 2026-12-02 | `feat`: 标签 v1.1（缩略图标签 chip 与网格常驻标签筛选条）— `3727b23` | `git revert 3727b23` |
| 2026-12-02 | `chore`: 补齐 `vue-tsc` + ESLint + Prettier + `rustfmt.toml` 工程护栏并接入 CI — `f1ec2ba` | `git revert f1ec2ba` |
| 2026-11-09 | `feat`: 标签 v1（批量打标 + 按标签筛选 + 可撤销）— 见提交 | `git revert <sha>`（标签表只新增，回退后库里数据仍在，不影响原图） |
| 2026-11-09 | `feat`: 选中照片可加入已有精选集（批量入册；`add_to_album` / `remove_from_album` + AlbumModal，3 个单测）— b9b9653 | `git revert b9b9653` |
| 2026-11-09 | `chore`: 发版 v0.2.3（间距 token 化；dmg 17.97 MiB / sha256 `def3a566…`；Release Latest；CI 绿）— 56cd4ac / tag v0.2.3 | 发新版本修，**不删 tag** |
| 2026-11-09 | `refactor`: 间距改走 token（零观感，292 处 / 402 次引用）— ab1e56b | `git revert ab1e56b` |
| 2026-11-09 | `chore`: 发版 v0.2.2（dmg 18.0 MiB / sha256 `f27d34bb…`；GitHub Release Latest；CI 绿）— 7386647 / tag v0.2.2 | 发新版本修，**不删 tag** |
| 2026-11-09 | `fix`: 进度提示 ⏳ 改线框图标 + 版本抬到 0.2.2 — 1a7a1d4 | `git revert 1a7a1d4` |
| 2026-11-09 | `refactor`: 审计整改 Top1-3（去 emoji 图标、颜色归位、动效收敛）— 903a4fd | `git revert 903a4fd` |
| 2026-11-07 | `feat`: 应用内检查更新（⌘K + 欢迎页入口，GitHub Release 比对 + 下载地址复制）— e1de2cb / 2a398ef | `git revert e1de2cb 2a398ef` |
| 2026-11-07 | 同步远端：main ac6b71c → 34e9a95（44 提交），拿到 tag v0.1.0/v0.2.0/v0.2.1；本地 21 处未提交改动 stash 暂存 | 恢复暂存：`git stash pop`；版本回退：`git reset --hard ac6b71c` |
| 2026-11-07 | `chore`: 发版 v0.2.1（版本号跟随安装包；dmg 16.97 MiB，sha256 `c86095f8…`）— c7997b7 / 1ee03e7 / tag v0.2.1 | 发新版本修，**不删 tag** |
| 2026-11-07 | `chore`: 发版 v0.2.0（浅色默认 + 新视觉，dmg 16.97 MiB，sha256 `91320c7d…`）— 80a7bc6 / 03d1788 / tag v0.2.0 | 发新版本修，**不删 tag** |
| 2026-11-06 | `feat`: 接入 ui-ux-pro-max 设计系统（暖纸底 + 中性石墨 + calm teal；投影只回浮层）— 057fe6d / 8dd750b | `git revert 8dd750b 057fe6d` |
| 2026-11-06 | `refactor`: 前端按微件视觉规范去装饰（tokens / styles / Storyline / EmptyState 等 8 文件，+163/−274）— 52ac1c5 | `git revert 52ac1c5` |
