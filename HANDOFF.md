# HANDOFF.md —— 交接记录（只追加，不改写）

> 每次停下（收工、换设备、换 agent）就在这里追加一段。最新的一段放最前面。
> 目的：接手的人不用问任何人，就知道"上一个人为什么停在这"。

---

## 2026-12-27 · Claude Code · 开发机（macOS）—— 发布 v0.4.0（全平台 + iCloud）

**为什么做**：用户要求一次性补齐本地 app、GitHub 全平台发布与 iCloud IPA/APK，并约定以后说「发布」就按此执行、1.0 前不做每日 nightly 预发布。

**做到哪**：
- **版本与提交**：版本号升到 `0.4.0`（`package.json` / `package-lock.json` / `tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / iOS `project.yml` + `Info.plist`，`tauri.properties` 由构建生成），`CHANGELOG.md` 新增 v0.4.0 条目；提交 `5d2d6ea chore: 发布 v0.4.0（跨设备同步 + 移动端）`，打 tag `v0.4.0`，推 `main` + tag，创建 GitHub Release `v0.4.0`（Latest）。
- **全平台产物**：
  - macOS `WanFlow_0.4.0_aarch64.dmg` 21,392,603 B，sha256 `e7bd5d09959c48d87d8ee45bc1b35d6fa9c18acddb4a9ec92362e258c5f7a5d8`（`tauri build` 的 dmg 步骤因挂载忙失败，清理 disk9 后用 `hdiutil create` 重新打包）。
  - Windows `.exe`/`.msi` 由 `release-windows.yml` 在 windows-latest 构建并上传（首次 tag 触发的运行遇同步测试桩 Windows 偶发断连；定位为监听 socket 非阻塞模式被 accept 继承，测试桩连接补 `set_nonblocking(false)`，测试代码提交 `1275784` 推 main 后 workflow_dispatch 构建成功）。
  - Android `WanFlow_0.4.0_arm64.apk` 64,113,973 B，sha256 `b73a4f2ce50a4ecb799e6c40195d2234bf2b28dec9b55ff481a1649fbd73ea41`（`tauri android build --apk --target aarch64 --ci` 生成 unsigned，`zipalign` + `apksigner` 用 `~/.android/debug.keystore` 签名，仅适合侧载）；已上传 Release 并复制到 iCloud Drive 根目录。
  - iOS `WanFlow_0.4.0_unsigned.ipa` 15,956,752 B，sha256 `91a65a72738a6b1735963b5e743f4491616d186b10db85a99cab6bdd0ffcfd`（`tauri ios build --target aarch64 --ci --no-sign`，未签名）；已上传 Release 并复制到 iCloud Drive 根目录。
  - iCloud Drive 根目录另有 `WanFlow-0.4.0.sha256`。
- **本地 app**：`/Applications/WanFlow.app` 已替换为 0.4.0（旧 0.2.9 备份 `/tmp/WanFlow-backup-0.2.9.app`），并已启动验证进程。
- **文档/约定**：`docs/发布与更新.md` 增补「全平台发布清单」（含 hdiutil 兜底、Android 签名、iOS 未签名 IPA、iCloud 复制、本地替换、nightly 约定）；`docs/同步与协作.md` 标题去掉「未发版」；写入长期记忆「发布流程约定」。仓库当前无 nightly workflow，无需禁用，1.0 前也不要新增。
- **注意**：tag `v0.4.0` 指向 `5d2d6ea`，其后 `main` 上的 `1275784` 仅改 `#[cfg(test)]` 测试桩，不进入发布二进制；Windows 安装包由 main 构建（与 tag 的差异仅为测试代码）。

**验证**：
- 发布前：`cargo test --lib` 130 passed / 0 failed / 2 ignored；`node --test` 3 passed；`npm run typecheck` / `lint` / `build` 通过。
- 产物核对：dmg 与 `/Applications/WanFlow.app` 的 `CFBundleShortVersionString` 均为 `0.4.0`；APK `aapt2 dump badging` 显示 `com.wanflow.app`、versionCode 4000、versionName 0.4.0、native-code arm64-v8a，`apksigner verify` 通过；IPA 解包含 `Payload/WanFlow.app`，Info.plist 0.4.0，`codesign` 确认未签名。
- Windows workflow 结果见 Release assets（`.exe` / `.msi`）。

**回滚**：`git revert 5d2d6ea`（版本回退/撤销发布提交）；`git revert 1275784`（撤销测试修复）；已发布 tag 不删，有问题发新版本修；本机可恢复旧 app：`rm -rf /Applications/WanFlow.app && cp -R /tmp/WanFlow-backup-0.2.9.app /Applications/WanFlow.app`；iCloud 文件与 GitHub Release 资产需手动删除。

**为什么停**：全平台发布与分发已完成（GitHub Release `v0.4.0` 五个资产齐全，iCloud 已放 IPA/APK/SHA256，本地 app 已更新启动），等待用户在真机安装验收。

## 2026-12-19 · Claude Code · 开发机（macOS）—— 跨设备同步与协作（三种承载，未发版）

**为什么做**：跨设备联动需要云服务 / 网盘 / NAS 承载“工程文件”（取舍、星级、时间、标签、精选集、项目），要求所有平台都能同步、协作、合并修改，同时守住原图非破坏第一原则（只同步旁车元数据，原图一字节不动）。

**做到哪**：
- **同步引擎 `src-tauri/src/sync.rs`**：
  - 操作日志 `SyncOp{id, device, actor, ts, lamport, kind, subject, payload}`；每设备只写自己的 `devices/<uid>.json`，共享根 `wanflow-sync.json` 清单；媒体身份用 `content_hash`（空 hash 跳过），同一 hash 多副本共享取舍/星级/时间/标签，精选集/项目成员取本机最早副本。
  - 合并：按 `(ts, lamport, device, op_id)` 排序的确定性 LWW；字段/成员独立，`null` 清除取舍/星级/时间，`added:false` 退出成员，`deleted:true` 墓碑删精选集/项目；删除不会删照片。
  - 本地捕获：计算当前工程状态与 `sync_snapshot` 的 diff 自动生成操作，不侵入各业务命令；首次加入以 `ts=1` 基线；写入 `sync_ops` 后统一 merge/materialize 回既有表。
  - 写回：取舍/星级/时间/标签写 `actions(kind='sync', actor=…)` + `verdicts/time_overrides/tag_ops`（空串、`-1` 哨兵配合 `EFF_*` 清除，不改旧数据语义）；精选集/项目写 `albums/album_members/projects/project_members`，`sync_uid` 稳定标识（旧库自动补列并惰性补 uid）；同步 action 不进入本机撤销/重做栈，历史抽屉带 actor 且只读。
  - 传输层 `SyncStore`：`folder`（网盘同步目录/挂载 NAS）、`webdav`（复用 `DavClient`，补 `list_or_empty/get_bytes/put_bytes/ensure_parent_collections` MKCOL 递级建目录）、`cloud`（自托管 REST）。敏感信息只存本机 `sync_meta.config`，状态接口只返回 `hasSecret`，不写进共享空间/日志。
  - 命令：`sync_status / sync_configure / sync_now / sync_disconnect`（`sync_now` 异步 + `spawn_blocking`，`AppState.sync_busy` 防重入）；`db.rs` 新增 `sync_meta/sync_ops/sync_snapshot`、`actions.actor`、`albums.sync_uid`、`projects.sync_uid`。
- **自托管云服务 `sync-server/`**：零依赖 Node（18+）`server.mjs`，`GET/PUT /v1/workspaces/:ws/manifest`、`GET /v1/workspaces/:ws/devices`、`GET/PUT /v1/workspaces/:ws/devices/:uid`、`/healthz`；Bearer Token（`WANFLOW_SYNC_TOKEN`）、ID 校验、原子写、`Dockerfile`、`README.md`、3 条 `node:test`。
- **前端**：`api.ts` 同步类型/方法 + `HistoryEntry.actor`；新增 `SyncModal.vue`（三方式切换、称呼/设备名、网盘目录选择器、WebDAV 账密/远端目录、云服务地址/令牌/空间 ID/名称、连接后显示空间 ID/复制/设备列表/上次结果/立即同步/修改设置/断开；亮暗 + ≤860 单列 + ≤640 底部弹层，手机默认云服务）；`App.vue` 顶栏同步按钮（`Icon.vue` 新增 `sync`）、命令面板「协作」入口、Esc/Android 返回键/overlay 栈、同步后刷新与回执；`HistoryDrawer.vue` 同步记录显示「只读」，不显示撤到此处；`dev/mock.ts` 浏览器预览桩。
- **文档**：`docs/同步与协作.md`（三种承载部署、共享目录结构、op 类型、LWW 规则、落地方式、安全边界、明确限制）；`sync-server/README.md`；`.gitignore` 忽略 `sync-server/sync-data/`。

**验证**：
- `cargo test --manifest-path src-tauri/Cargo.toml --lib`：**130 passed / 0 failed / 2 ignored**（含 7 条 sync：目录集成合并取舍/标签/精选集/项目；并发编辑后写者胜并收敛；清除取舍/星级与标签撤销；时间修正与精选集移出/删除；只读撤销；WebDAV 与云服务经进程内 HTTP 桩两设备往返）。
- `cd sync-server && node --test`：3 passed（manifest/设备往返与列表、Bearer 鉴权、非法 ID/错配/方法拒绝）。
- `npm run typecheck` / `npm run lint` / `npm run build` 全绿；改动 `.vue` 新增行无硬编码颜色（scoped 样式仅 token，无 emoji，图标走 Icon.vue）。
- Android 模拟器（复用旧调试库）增量构建 `npx tauri android build --debug --apk --target aarch64 --ci` 成功；安装启动 → 打开同步弹窗（深/浅色截图：三方式、字段、已连接卡片、设备列表、底部弹层滚动均正常）→ 填本机 Node 云服务 `http://10.0.2.2:8787` 连接成功生成空间 ID → 立即同步上传 1 条本地操作 → 以第二设备 PUT 星级/标签 op → Android 同步显示「拉取 2 条…合并写入 2 项」→ DB 验证 `verdicts` 星级 5、标签 `tag_members` 3 副本、`actions(kind='sync', actor='妈妈/爸爸')`；历史抽屉两条同步记录显示「只读」、本地记录仍可撤到此处。桌面宽度 1280/800 用 WebView metrics 模拟核对亮暗样式（紧凑卡片 + ≤860 单列）通过。iOS 仅确保代码无平台专属分支，未重跑构建。
- 限制（已写入文档）：仅同步元数据；手动同步无后台监听；无端到端加密/每用户 ACL（云服务是共享令牌）；一个活动空间；含人物/设备的智能项目跳过并提示；时间备注不跨设备；AI/人脸/时钟偏移/评分不同步；旧素材空 hash 跳过。

**回滚**：`git revert <本次提交>`（新增表/列与 `sync_uid` 均为兼容加列，不删原图与既有整理数据；`sync-server` 整个目录随提交回退；本机测试空间数据在 `sync-server/sync-data` 或 `DATA_DIR` 可手动删除）。

**为什么停**：三种承载 + 合并 + 全平台界面与文档已完成并通过单测、Node 协议测试与 Android 模拟器端到端；待两台真实家庭设备 + 真实网盘/NAS/WebDAV 验收后再决定发版与是否补自动同步/端到端加密。

## 2026-12-19 · Claude Code · 开发机（macOS）—— 移动端基础支持（iOS / Android，未发版）

**查出什么**：仓库此前只有移动端图标素材与 `RESEARCH.md` 提及，没有 Tauri 移动入口、原生工程或移动端导入链路；`src-tauri/gen/` 整目录被 `.gitignore` 忽略。

**做到哪**：
- **原生工程与入口**：`#[cfg_attr(mobile, tauri::mobile_entry_point)]`；生成 `src-tauri/gen/apple`（iOS 15.0，`com.wanflow.app`）与 `src-tauri/gen/android`（minSdk 24 / targetSdk 37）；`.gitignore` 改为只放行两个原生工程源码目录，`build/`、`Externals/`、`jniLibs/`、`.tauri/`、`.gradle/` 等仍忽略。
- **移动数据落盘**：`lib.rs` 在 Android/iOS 用 `app_data_dir()`（桌面仍用 `app_cache_dir()`），DB / 缩略图 / `mobile_inbox` 都在应用私有区。
- **手机相册导入链路**：新增 `src-tauri/src/mobile.rs`、命令 `import_mobile_media`、Android 桥接插件 `MobileBridgePlugin.kt`。
  - 系统选择器多选后复制到应用私有 `mobile_inbox/<YYYYMMDD-HHMMSS>/`，以 `FolderProvider` kind `mobile` 入池（来源标签 `手机相册 · MM-DD HH:mm`），原片只读；重复导入生成独立批次，副本折叠照常生效。
  - iOS：`tauri-plugin-dialog` 的 `open({multiple:true,pickerMode:"media"})` 返回本地临时副本路径，Rust 复制并保留 mtime（支持 `file://` 与百分号解码、文件名净化/去重）。
  - Android：`tauri-plugin-dialog` 返回 `content://` URI，由 Kotlin `ContentResolver` 复制进私有区；读取 provider 的 `datetaken` / `date_modified` 写回文件 mtime（Android Photo Picker 不提供原文件名，只给别名如 `22.jpg`，后缀保留；拍摄时间仍正确）。
  - Rust 单测 3 条（file URL/解码、路径穿越清理、保 mtime 与重名去重）；`commands.rs` 手机导入进度文案、`rescan_source` 接受 `mobile`、`migrations.rs` / `folder.rs` 允许 `mobile`。
- **移动端界面**：`App.vue` / `api.ts` / `EmptyState.vue` / `ImportModal.vue` / `ExportModal.vue` / `WanpackModal.vue` / `SmartPanel.vue` / `Lightbox.vue` / `Storyline.vue` / `Icon.vue` / `styles.css` / `index.html`。
  - 空状态与导入弹层改为手机相册入口；顶栏/网格/底部 Dock/选集动作栏/底部弹层/安全区/触控按钮/灯箱关闭按钮/视频占位（新增 `video` 图标）；`viewport-fit=cover`。
  - 导出目录/整库包/本地 ONNX 等桌面专用入口在手机端给出明确提示；检查更新不向移动端推送桌面安装包。
  - Android 返回键：先关浮层/大图/选区，网格回故事线，再按退出（需 `capabilities/default.json` 加 `core:app:allow-exit`，漏掉会静默拒绝 `exit`）；`setSystemBars` 切换状态栏/导航栏图标明暗（`applyTheme()` 调用）。
  - iOS 暗色切换暂隐藏（缺原生状态栏样式桥接，避免暗色下状态栏图标看不清）。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过；`cargo test --manifest-path src-tauri/Cargo.toml --lib` **123 passed / 0 failed / 2 ignored**。
- Android 模拟器（`litmus_test`，`-gpu host`）端到端：`npx tauri android build --debug --apk --target aarch64 --ci` → 安装启动 → 空状态 → 系统相册多选 3 项（2 图 1 视频）→ 复制进 `/data/user/0/com.wanflow.app/mobile_inbox/...` → DB `kind=mobile` 3 条且有缩略图 → 网格/故事线/灯箱/选区动作栏/命令面板/暗色主题（状态栏图标白色）均正常；再次导入生成新批次并出现重复徽标；返回键序列验证：弹层关闭 → 网格回故事线 → 故事线退出，网格选区按返回只清选区不切视图；复制后 mtime 保持原拍摄时间（1797693744 / 1797693747）。
- iOS 模拟器（iPhone 17 Pro，iOS 26.5）：`npx tauri ios build --debug --target aarch64-sim --ci --no-sign` 成功，`simctl install/launch` 成功并截图确认移动端首页布局与 CTA 正常。**限制**：本机 Xcode 缺 Simulator.app GUI 无法点触，系统相册选择器（PHPicker）导入未人工点测；真机签名/上架未配置。
- 本次 `.vue` 新增行硬编码颜色检查：`✓ 新增行无硬编码颜色`（存量 `EmptyState.vue` / `Storyline.vue` 旧色未动）。
- 命令与本机环境坑已写入 `STATE.md`「当前环境的坑」：Android 构建 env、iOS SDK/runtime 版本 shim、SwiftShader 截图重影、`adb -s`。

**回滚**：`git revert <本次提交>`；生成的 `src-tauri/gen/` 随提交一起移除；已安装的 Android 调试 APK / iOS 模拟器 App 需手动卸载。无数据库 schema 破坏性变更（只扩展 `mobile` 来源 kind）。

**为什么停**：基础移动端支持已实现并在 Android 模拟器跑通，iOS 构建/启动通过；下一步需真机验收（尤其 iOS 相册选择器、签名发布）后再决定发版与后续打磨。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 发布：跨平台核查 + 安装包

**做到哪**：
- 核查第 1–5 批跨 mac / Windows：后端 SQLite（含 JSON1）、项目/校时/元数据/筛选逻辑均与平台无关；发现并修复跨平台缺口：
  - `clip.rs`：模型缓存目录按平台选择（macOS `Library/Caches`、Windows `%LOCALAPPDATA%\com.wanflow.app\models`、Linux `XDG_CACHE_HOME`），不再写死 `HOME`。
  - `source/photos.rs` + `commands.rs::app_platform` + `ImportModal.vue`：非 macOS 不再露出会失败的图库导入；页面明确提示仅 macOS，并引导 Windows 用 iCloud 本地目录 +「本地文件夹」。`home_dir` 增加 `USERPROFILE` 回退。
  - 路径兼容：`ImportModal` / `TaskProgress` / `ExportModal` 路径切分兼容 `\`；`analyze.rs::short_name` 兼容 Windows；`migrations.rs::trim_trailing_slash`、`wanpack.rs::remap_one` 兼容反斜杠；`export.rs` 测试去掉 Unix 专属权限 API 依赖并让路径断言跨平台。
  - `api.ts::checkUpdate`：按 `navigator.userAgent` 选择 Windows `.exe`/`.msi`、macOS `.dmg`（避免 Windows 用户被导向 dmg）。
- 版本升 **v0.3.1**：`package.json` / `package-lock.json` / `src-tauri/tauri.conf.json` / `src-tauri/Cargo.toml` / `src-tauri/Cargo.lock`；`CHANGELOG.md` 新增 v0.3.1 条目；`docs/发布与更新.md` 补 Windows 构建流程。
- 新增 `.github/workflows/release-windows.yml`（tag `v*` 或手动触发，windows-latest 跑 `cargo test --lib` + `npm run tauri build`，上传 `.exe`/`.msi` artifact）。
- 构建 macOS 安装包并发布 GitHub Release v0.3.1；Windows 安装包由 Actions 构建后上传同一 Release。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**120 passed / 0 failed / 2 ignored**。
- macOS dmg `WanFlow_0.3.1_aarch64.dmg` 20,784,901 B（19.82 MiB），sha256 `e8484818beaee9f376a967373dbb9e45e371c765f29533396fb700a7a04ff02d`（`hdiutil verify` 通过，Info.plist 版本 0.3.1）；GitHub Release `v0.3.1` 已上传。
- Windows（GitHub Actions run `50500166344`，windows-latest）：`cargo test --lib` **119 passed / 0 failed / 2 ignored**；`npm run tauri build` 产出并上传 Release：`WanFlow_0.3.1_x64-setup.exe` 10,941,735 B（sha256 `d431cf4b624513bdc8c70fc6f5036df0f46339f32806ac47716d136a36713aec`）与 `WanFlow_0.3.1_x64_en-US.msi` 24,981,504 B（sha256 `e1ce20ca1c885cb014fcd71c5d56b39c2388d72d7150f4843a821f7feba1102a`）。首次 Windows CI 暴露并修复 `wanpack::tests::swap_backup_keeps_wal_and_recent_commits` 在 Windows 文件锁下的测试问题（`e615f5f`，仅测试）。
- 本报告只含代码与构建验证；未做真机 UI 点测。

**回滚**：`git revert <跨平台修正 sha> <发布 sha>`；已发布 tag 不删，发新版本修。

**为什么停**：v0.3.1 跨平台修正完成并发版；下一步真机验收第 2–5 批与 Windows 安装包，再推进 WebDAV/NAS 远端引用式或时间证据诊断。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 第 5 批：照片图库相簿 / 关键词 / 人物筛选

**做到哪**：
- `commands.rs`：
  - `ListQuery` 新增 `photos_album` / `photos_keyword` / `photos_person`；`push_photos_meta_filters` 用 `json_each` 对 `carriers.meta_json` 的 `albums` / `keywords` / `persons` 数组做精确文本匹配；值用单引号转义，带注入测试。
  - 新增 `PhotosMetaFacets` / `MetaFacet` 与 `photos_meta_facets` 命令（`photos_meta_facets_conn` 可测）：按 `COUNT(DISTINCT media_id)` 聚合相簿/关键词/人物，按数量降序、名称排序，每类最多 200 个；损坏 JSON 回退 `{}`。
  - 新增单测 `photos_meta_facets_and_array_filters`（facets 统计、带引号相簿名、注入字符串、关键词/人物/组合筛选）。
- `projects.rs`：`ProjectQuery` 新增三个字段，`is_empty` / `push_where` / `to_list_query` 全链路接入，智能项目可保存并计数。
- 前端：
  - `src/api.ts`：`MetaFacet` / `PhotosMetaFacets`、`photosMetaFacets()`、`listMedia` 与 `ProjectQuery` 新增三个字段。
  - `App.vue`：`refresh` 先取 facets 并校验已选值；网格筛选条新增「图库」分组三个下拉（全部相簿/全部关键词/全部人物，带数量）；`resetFilters` 清空；当前筛选摘要与智能项目保存包含三项；命令面板可清除对应筛选。
  - `styles.css`：`.subbar-select` token 色样式。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**120 passed / 0 failed / 2 ignored**。
- 本次改动 `.vue` 硬编码颜色检查：`✓ 本次改动无硬编码颜色`。
- 未做真机 UI 点测。

**回滚**：`git revert <本次提交 sha>`（无 schema 改动，旧库直接可用）。

**为什么停**：Photos 元数据筛选闭环与测试完成；下一步可真机验收第 2–5 批，再推进 WebDAV/NAS 远端引用式或时间证据诊断。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 第 4 批：照片元数据详情 + 图库收藏筛选

**做到哪**：
- `commands.rs`：
  - 新增 `MediaMetadata`（camera_make / camera_model / software / exif_offset_min / gps_lat / gps_lon / source_meta）；`MediaItem.metadata` 默认空，通过独立查询 `attach_media_metadata` 回填，不动 `MEDIA_COLS` 列序。
  - `source_meta` 取该 media 的副本中优先 Photos 来源的 `carriers.meta_json`（非空字段才算有值）；空对象/无 EXIF 不生成空 metadata。
  - `ListQuery.favorite_only` + `push_favorite_filter`：`EXISTS carriers ... json_extract(meta_json,'$.favorite') = 1`；智能项目 `ProjectQuery.favorite_only` 同步保存并在计数/浏览时生效。
  - 新增单测 `list_media_attaches_metadata_and_filters_photos_favorites`（EXIF 字段、source_meta、空 meta 处理、收藏筛选）。
- 前端：
  - `src/api.ts`：`SourceMeta` / `MediaMetadata`、`MediaItem.metadata`、`ProjectQuery.favoriteOnly`、`listMedia(favoriteOnly)`。
  - `Lightbox.vue`：底栏新增「详情」按钮，打开右上角元数据面板（相机/软件/EXIF 时区/GPS；Photos 收藏/标题/描述/人物/关键词/相簿/地点/图库日期/UUID）；与副本面板互斥，切换照片自动关闭；无元数据时给出说明；新增 `info` 线框图标。
  - `App.vue`：网格顶栏「仅图库收藏」复选框、命令面板切换、Dock 清除 chip；`refresh` 传 `favoriteOnly`；`resetFilters` 复位；当前筛选摘要/智能项目包含图库收藏。
  - `styles.css`：新增 `.lb-details` 元数据行/标签样式，全 token 色，无硬编码颜色。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**119 passed / 0 failed / 2 ignored**。
- 本次改动 `.vue` 硬编码颜色检查：`✓ 本次改动无硬编码颜色`。
- 未做真机 UI 点测。

**回滚**：`git revert <本次提交 sha>`（无 schema 改动；旧版本忽略新增响应字段即可）。

**为什么停**：Photos/EXIF 元数据展示与收藏筛选闭环、单测完成；下一步可真机验收并推进 WebDAV/NAS 远端引用式或时间证据诊断。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 第 3 批：按设备时钟偏移校时

**做到哪**：
- 新增 `src-tauri/src/device_time.rs`（`lib.rs` 注册命令，无 schema 变更，复用 `devices.clock_offset_sec`）：
  - `set_device_clock_offset(id, offset_sec)`：保存设备时钟偏差（±30 天上限），不改照片；
  - `device_time_preview(device_id, offset_sec)`：dry-run 返回 `DeviceTimePreview`（device/offset/total/changed/skipped/rows），按 `media.device_id` 或 `carriers.device_id` 找设备关联照片；已有生效时间修正的跳过、修正后超出 1980–2100 的跳过；否则 `new = old - offset_sec`；
  - `device_time_apply(device_id, offset_sec)`：事务内重算预览、写一条 `actions(kind='device_time')` 与逐张 `time_overrides`，同步保存设备偏差；无变化时拒绝而不是叠加；
  - 单测 2 条：`preview_skips_existing_override_and_apply_is_undoable`、`preview_zero_offset_and_carrier_association_and_limits`（含撤销后恢复、副本设备关联、边界与非法输入）。
- 前端：
  - `src/api.ts`：`DeviceTimePreview`、`setDeviceClockOffset`、`deviceTimePreview`、`deviceTimeApply`。
  - `src/components/DeviceTimeModal.vue`：读取设备当前偏差并回填小时/分钟；支持预览、应用（显示将修正 N 张）、只保存偏差；表格展示当前/新时间、来源与说明；修改输入会清空旧预览；全 token 色与线框图标。
  - `src/components/ImportModal.vue`：设备行显示已保存偏差 chip（`+1时30分` 样式）和「校时」按钮，emit `deviceTime`。
  - `src/App.vue`：挂载 `DeviceTimeModal`、纳入 Esc 关闭栈与 anyOverlay；应用后 toast + 刷新列表；`ImportModal @device-time` 接上。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**118 passed / 0 failed / 2 ignored**。
- 本次改动 `.vue` 硬编码颜色检查：`✓ 本次改动无硬编码颜色`。
- 未做真机 UI 点测。

**回滚**：`git revert <本次提交 sha>`（无 schema 改动；回滚后已应用的时间修正仍在库里且仍可在旧版本里通过撤销/历史处理）。

**为什么停**：按设备校时闭环与测试完成；下一步可真机验收，再推进 Photos 完整元数据 / WebDAV/NAS 远端引用式或时间证据诊断。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 第 2 批：项目 / 智能项目容器

**做到哪**：
- 数据模型（`db.rs` 启动时 `CREATE TABLE IF NOT EXISTS`，旧库自动补表，无破坏性迁移）：
  - `projects(id, name, note, kind, manual|smart, query_json, created_at, updated_at)`；
  - `project_members(project_id, media_id, added_at)`，主键 `(project_id, media_id)`。
- 新增 `src-tauri/src/projects.rs`（`lib.rs` 注册命令）：
  - `list_projects` / `create_project` / `update_project` / `delete_project` / `add_to_project` / `remove_from_project`；
  - 手工项目按 `project_members` 汇总；智能项目把当前筛选保存为 `ProjectQuery`（`decision` / `dupOnly` / `tagId` / `albumId` / `personId` / `sourceId` / `deviceId`），`list_projects` 每次动态计算数量；
  - `project_where_clauses` 展开供 `list_media` 使用；`ListQuery` 新增 `project_id`，与折叠、人物/来源/设备等筛选可叠加；
  - 校验：项目名非空且 ≤80 字；智能项目至少一个筛选条件且 decision 合法；智能项目拒绝手工加入/移出；项目不存在/数据损坏返回恒假条件避免误显示全库；
  - 单测 2 条：`manual_project_membership_filter_and_delete`、`smart_project_uses_saved_query_and_counts`。
- `commands.rs`：抽出 `push_media_filters` 供 `ListQuery` 与 `ProjectQuery` 共用；`list_media_conn` 改为 `pub(crate)`。
- 前端：
  - `src/api.ts`：`ProjectQuery` / `ProjectItem`、`listMedia(projectId)`、项目 CRUD 与加入/移出方法。
  - `src/components/ProjectModal.vue`：项目列表（手工/智能标签与数量）、选中后可打开/删除（二次确认）/加入所选/移出所选、新建手工项目（有选区时可一并收下）、行内改名、将当前筛选保存为智能项目（显示当前筛选摘要）。
  - `src/App.vue`：顶栏「项目」入口、筛选条项目分组与 chip、Dock「项目」按钮与项目筛选 chip、命令面板「项目…」及按项目查看/清除；打开项目时清掉其它筛选，保证看到项目本身；`refresh` 先刷新项目列表并校验当前项目筛选。
  - `Icon.vue` 新增 `project` / `edit` 线框图标；颜色全走 token。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**116 passed / 0 failed / 2 ignored**。
- 本次改动 `.vue` 硬编码颜色检查：`✓ 本次改动无硬编码颜色`。
- 未做真机 UI 点测（留待下一轮）。

**回滚**：`git revert <本次提交 sha>`（新表为追加式；回滚后项目表残留不影响旧代码，原图/决策/标签/精选集完全不受影响）。

**为什么停**：项目容器后端 + 前端闭环与单测完成；下一步可真机验收项目/智能项目、人物/来源/设备筛选与设备管理，再推进 Photos 完整元数据、WebDAV/NAS 远端引用式。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 第 2 步首片：人物/来源/设备筛选 + 多设备管理

**做到哪**：
- `commands.rs`：
  - `ListQuery` 新增 `person_id` / `source_id` / `device_id`（均可选）；人物按 `faces.person_id` 匹配，来源/设备按 `m.source_id`/`m.device_id` 或 `carriers` 同源/同设备匹配；筛选在折叠分组之前生效，可与 `collapse_duplicates` 叠加。
  - `DeviceItem` 增加 `owner_name`（`list_devices` 左联 `persons`）；新增 `create_device` / `set_device_owner` / `set_source_device` 命令（`create_device_conn`、`validate_owner`、`set_device_owner_conn`、`set_source_device_conn` 便于单测）。`set_source_device` 在事务内同步更新 `sources.device_id`、`carriers.device_id`、`media.device_id`，并校验来源与设备存在。
  - 新增单测 `list_media_filters_by_person_and_source`、`device_management_links_source_and_media`。
- `family.rs`：`family_remove` 删除家人前先将 `devices.owner_person_id` 置空，避免外键开启时失败。
- `lib.rs`：注册 `create_device` / `set_device_owner` / `set_source_device`。
- `src/api.ts`：`listMedia` 增加 `personId`/`sourceId`/`deviceId`；`DeviceItem.ownerName`；`createDevice`/`setDeviceOwner`/`setSourceDevice`。
- 前端：
  - `FamilyPanel.vue`：成员行和已命名聚类卡片加「看照片」，emit `browsePerson`。
  - `ImportModal.vue`：来源行加「看照片」（`browseSource`）；管理页新增设备区块（新建、改名、归属家人下拉、按设备看照片）与来源行设备下拉改绑（`browseDevice`、`changeSourceDevice`）。
  - `App.vue`：新增 `personFilter`/`sourceFilter`/`deviceFilter` 状态、查询参数与筛选条 chip；家人/来源/设备「看照片」统一关闭弹窗、切网格并刷新；全部走 token 色与 `Icon.vue`。

**验证**：
- `npm run typecheck`、`npm run lint`、`npm run build` 通过。
- `cargo test --manifest-path src-tauri/Cargo.toml`：**114 passed / 0 failed / 2 ignored**。
- 本次改动 `.vue` 硬编码颜色检查：`✓ 本次改动无硬编码颜色`。
- 未做真机 UI 点测（留待下一轮）。

**回滚**：`git revert <本次提交 sha>`（无数据库 schema 变更，回滚后旧库可直接用）。

**为什么停**：第 2 步首片按计划完成并通过静态检查与单测；接下来可真机验收筛选/设备管理，再推进 Photos 完整元数据、项目容器或 WebDAV/NAS 远端引用式。

## 2026-12-19 · Claude Code · 开发机（macOS）—— 1B 真机冒烟 + v0.3.1 1C 资产视图最小可用

**做到哪**：先 `npm run tauri dev` 在真实应用里冒烟 1B，再完成 `docs/PLAN-v0.3.1-asset-pool.md` 的 1C：
- `commands.rs`：
  - `ListQuery` 新增 `collapse_duplicates`（默认 false，老调用/老行为不变）；折叠时先按现有筛选构造 `matched`（保留 `MEDIA_COLS` 列序，追加 `asset_id`），按 `COALESCE(asset_id, -id)` 分组取 `id` 最小的一条，`total` 为分组数；`asset_id` 为空的老数据每行自成一组。
  - 新增 `asset_carriers(asset_id)` 命令（`CarrierItem`：asset/media/source/label/kind/device/name/locator/locator_kind/cached_path/size/mtime/etag/availability/is_primary/batch/last_seen_at/media_path），主副本优先排序；`lib.rs` 注册。
  - 单测 `collapse_duplicates_groups_by_asset_and_asset_carriers_lists_sources`。
- 前端：
  - `src/api.ts`：`CarrierItem`、`listMedia(...collapseDuplicates)`、`assetCarriers`。
  - `App.vue`：网格 Dock 新增「折叠副本 / 已折叠副本」开关（写 `localStorage` `wanflow-collapse-dups`，切换清空选区并重查；命令面板同步加一条）；只影响显示，不改副本决策/标签。
  - `PhotoGrid.vue`：`carrierCount > 1` 时左上角显示「×N 副本」按钮（点击进灯箱看来源），aria-label 带「同一张有 N 个副本」。
  - `Lightbox.vue`：详情栏显示「同一张有 N 个副本」按钮，点击展开副本面板：主副本标记、来源名/类型、设备、大小、可用性、locator；明确提示「决策、标签与精选集仍按单条记录保存」；切换照片自动关闭。
  - `styles.css`：新增样式全部走 token（Dock 开关、网格副本角标、灯箱副本面板、≤640 面板内缩），无硬编码颜色。
- 文档：STATE / 本段。

**1B 真机冒烟（macOS dev app，真实窗口）**：
- 启动 `npm run tauri dev`，窗口正常渲染新导入弹窗/来源管理。
- 在原生目录选择器验证时落到了默认 `~/Documents`（只读索引，未改任何原文件），导入 300 张：`sources=1, batches=1, media=300, assets=262, carriers=300`，每个 asset 恰有 1 条 primary（共 262），38 条重复副本共享 asset。
- 来源管理页显示「本地文件夹 / Documents / 300 张 / 本机（macOS）/ 含元数据 / 本地引用 / 上次同步」；点「重新同步」后 `sources=1, batches=2`（第 2 批 inserted=0, unchanged=300），media/assets/carriers 数量不变，验证 source 复用。
- 1C 冒烟：网格开启折叠后灯箱计数从 300 变为 262（重复的 `496dabb20a2d0fe8.png` 被折叠）；卡片/灯箱显示「同一张有 2 个副本」；副本面板列出主副本与第二条副本（含来源、设备、大小、路径）。
- 冒烟产生的缓存（只包含本次创建的 DB/缩略图）已整体移到 `/tmp/wanflow-1b-smoke/`，`~/Library/Caches/com.wanflow.app/` 已恢复为仅 `models/`；折叠开关已复位为关。

**为什么停**：1C 按设计稿完成并自测通过；跨副本合并决策/标签/相册按设计不做（需单列 dry-run 方案）。未做真实家庭照片库验收。

**下一个动作**：用真实家庭照片跑一遍导入/重扫/折叠/副本面板，确认后决定 v0.3.1 发版或进入第 2 步（Photos 完整元数据、人物筛选接入 ListQuery、项目容器、WebDAV 远端引用式）。

**验证**：
```bash
cargo test --manifest-path src-tauri/Cargo.toml   # 112 passed / 0 failed / 2 ignored
npm run typecheck && npm run lint && npm run build
git diff --name-only | grep '\.vue$' | xargs grep -nE '#[0-9a-fA-F]{3,8}\b|\brgba?\(' || echo "✓ 本次改动无硬编码颜色"
```

**回滚**：`git revert <本轮提交>`（纯代码；不改库表/原图；折叠字段默认关闭，回滚后恢复旧网格行为）。

**未提交的改动**：无（仅未跟踪 `.mimosa/`，勿动）。

---

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 1B SourceProvider 抽象与导入收口

**做到哪**：按 `docs/PLAN-v0.3.1-asset-pool.md` 完成 1B，现有导入行为保持等价并增强元数据与素材池关联：
- `src-tauri/src/asset.rs`（新）：`upsert_asset`（按 `content_hash`，新 phash 非空才补全）、`upsert_carrier`（`(source_id, locator)` 幂等，兼容 source_id=NULL；每个 asset 维持恰好一个可用 primary）、`primary_carrier` / `carrier_count`，含单测。
- `src-tauri/src/meta.rs`（新）：用现有 `kamadak-exif` 只读抽取 Make / Model / Software / OffsetTimeOriginal|OffsetTime|OffsetTimeDigitized（分钟）/ GPS 经纬度（含 S/W 符号）；HEIC/AVIF 或非图片静默返回空值。新增合成 EXIF JPEG 测试夹具与单测。
- `src-tauri/src/source/`（新）：
  - `mod.rs`：`Capability` / `SourceEntry` / `EntryMetadata` / `ListResult` / `SourceProvider` trait；`find_or_create_source` 按 fingerprint 复用（并认领旧 fingerprint=NULL 的重复来源）、`create_batch` / `finish_batch`、`import_from_source` 统一编排（test → source → batch → list → materialize → scanner 入库 → 收尾游标）。
  - `folder.rs`：本地文件夹 / QQ·微信导出目录，原地引用，capabilities 含 `reference`。
  - `photos.rs`：macOS 照片图库，优先 `osxphotos query --json`（自定义图库传 `--library`；uuid/albums/favorite/keywords/location 等写 `meta_json`，缺失字段为 null；iCloud 未下载跳过计数），失败/未安装回退直扫 `originals`。
  - `webdav_provider.rs`：包装 `webdav.rs`，记录远端 locator / size / mtime / etag，增量沿用 size+mtime 跳过，下载暂存到 `cache/webdav_<source_id>`，来源就绪时更新 `staging_path` 并写系统钥匙串；`webdav.rs` 补 `DavEntry.etag` 与 `list_recursive_checked`（目录边界取消检查）。
- `scanner.rs`：`FileRow` 增加 locator/batch/device/EXIF/meta_json；每块事务里先 upsert media（含 asset_id 回填等新列）再 upsert assets/carriers，media id 用 `RETURNING id`；保留旧 `scan_core` / `ingest_paths` 入口与 `MEDIA_COLS` 列序不动；新增扫描写 EXIF/素材池单测。
- `commands.rs`：`import_folder` / `import_photos_library` / `import_webdav` / `rescan_source` 全部改走 `source::import_from_source`；新增 `import_photos_library_at` 支持自定义图库路径；移除旧 `create_source` 与重复的图库/WebDAV 下载代码；`unlink_source` 在事务里断开 carriers/media 的 source 与 batch 关联、删除该来源批次后再删来源（适配外键约束）；`list_sources` 增加 `capabilities` / `deviceId` / `deviceName` / `duplicateOf`，`mediaCount` 优先 carriers 并回退 media；`MediaItem` 增加 `assetId` / `sourceId` / `deviceId` / `carrierCount`（独立查询回填，不动 `MEDIA_COLS`）；新增 `list_devices` / `set_device_name`。
- `migrations.rs`：暴露 `default_device_id(conn)` 供导入/scanner 复用默认设备。
- `lib.rs`：注册 `asset` / `meta` / `source` 模块与 `import_photos_library_at`、`list_devices`、`set_device_name`。
- 前端：`src/api.ts` 补 `MediaItem` / `SourceItem` / `DeviceItem` 新字段与 `importPhotosLibrary(path?)` / `listDevices` / `setDeviceName`；`src/components/ImportModal.vue` 来源管理显示设备名、能力标签、旧重复来源提示，照片图库页支持输入或选择其他 `.photoslibrary` 路径（默认仍是 `~/Pictures/Photos Library.photoslibrary`）；`src/dev/mock.ts` 补新字段。
- 新增单测 4 类（含原有调整）：`source::tests::find_or_create_source_reuses_fingerprint`、`source::tests::folder_provider_lists_and_marks_reference`、`source::tests::duplicate_hash_files_share_asset_but_keep_carriers`、`meta::tests::extracts_make_model_gps_and_offset_time`，另补 scanner EXIF 写入、asset/carrier primary、webdav etag、unlink 外键回归、offset 解析等测试。

**为什么停**：1B 按设计稿完成并自测通过；未开始 1C（资产视图最小可用），未在真机 Tauri 里手测新导入弹窗/图库选择。

**下一个动作**：先 `npm run tauri dev` 真机验收 1B（重复导入同一文件夹应复用来源；重新同步；来源管理看到设备/能力/旧重复提示；照片图库可选路径；WebDAV 取消下载）；确认后做 1C 资产视图最小可用。

**别踩**：
- 本环境 SQLite 外键约束是开启的：删除 `sources` 前必须处理 `import_batches`、`carriers` 引用（`unlink_source_conn` 已做）；新增引用 sources 的表也要同步处理。
- `MEDIA_COLS` 列序不能动（`smart.rs` 按下标读 score 等列）；新字段一律单独查询回填。
- WebDAV 本步仍是下载到 staging 的本地暂存，不是远端按需取原片；密码仍只进钥匙串。
- 旧重复来源只标记 `duplicateOf` 提示，不自动删除、不自动合并 decisions/tags。
- `rustfmt` 只对新增文件（`asset.rs` / `meta.rs` / `source/*`）跑过；不要再直接 `rustfmt lib.rs`。
- 真机 `~/Library/Caches/com.wanflow.app/` 目前无真实 `wanflow.db`，未做真实库迁移/导入冒烟。

**验证方式**：
```bash
cargo test --manifest-path src-tauri/Cargo.toml   # 111 passed / 0 failed / 2 ignored
npm run typecheck && npm run lint && npm run build
git diff --name-only | grep '\.vue$' | xargs grep -nE '#[0-9a-fA-F]{3,8}\b|\brgba?\(' || echo "✓ 本次改动无硬编码颜色"
```

**回滚**：`git revert <本轮提交>`（纯代码改动 + 新文件；1A 的表结构保留，旧代码忽略新表/新列仍可开库；不触碰原图）。

**未提交的改动**：无（仅未跟踪的 `.mimosa/`，勿动）。

---

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 1A 数据模型与迁移

**做到哪**：按 `docs/PLAN-v0.3.1-asset-pool.md` 完成 1A（纯后端、零行为变化）：
- `src-tauri/src/db.rs`：新增 `devices` / `import_batches` / `assets` / `carriers` / `schema_migrations` 表；`media` 追加 `asset_id` / `batch_id` / `device_id` / `camera_make` / `camera_model` / `software` / `exif_offset_min` / `gps_lat` / `gps_lon`；`sources` 追加 `fingerprint` / `capabilities` / `cursor` / `device_id` / `timezone_hint` / `meta_json`；新增索引与唯一 fingerprint 部分索引；`init` 末尾调用 `migrations::run`。
- `src-tauri/src/migrations.rs`（新）：`asset_pool_v1`。已有 media 的库先 `wal_checkpoint(TRUNCATE)` + `VACUUM INTO '<db>.bak-assetpool-<ts>'`，再单事务回填：默认设备、按 `content_hash` 建 asset（空 hash 用 `legacy:<media.id>`）、`media.asset_id`、每 media 一条 carrier（同 asset 最小 media.id 为 primary）、旧重复来源只给最早一条写 fingerprint、写迁移记录。幂等。
- 单测 3 个：旧库回填且保留 media/verdict 数据与 id、重复打开不重跑不重复备份、fresh DB 不备份且记录迁移、fingerprint 归一化。

**为什么停**：1A 完成并自测通过；未开始 1B。

**下一个动作**：1B —— 新增 `source/`（`SourceProvider` + folder/photos/webdav provider）、`meta.rs` EXIF 抽取、`scanner` 写 asset/carrier/batch/device、`list_sources` 暴露新字段。

**别踩**：
- 只对单个文件跑 `rustfmt`，**不要直接 `rustfmt src/lib.rs`**：会沿 `mod` 递归格式化整个 crate（本次已回退误改的 16 个文件）。
- 迁移备份使用 `VACUUM INTO`，不能绑参数，路径单引号要双写转义。
- 本机 `~/Library/Caches/com.wanflow.app/` 目前只有 `models/`，没有真实 `wanflow.db`；之前误用 `sqlite3` 在该路径创建过 0 字节空库，已删除，未产生用户数据。

**验证方式**：
```bash
cargo test --manifest-path src-tauri/Cargo.toml   # 99 passed / 0 failed / 2 ignored
npm run typecheck && npm run lint && npm run build
```

**提交范围**：`src-tauri/src/db.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/migrations.rs`、`STATE.md`、`HANDOFF.md`。

## 2026-12-19 · Claude Code · 开发机（macOS）—— v0.3.1 统一素材池设计稿

**做到哪**：新增 `docs/PLAN-v0.3.1-asset-pool.md`，把路线图第 1 步拆成可落地的设计：`assets/carriers/devices/import_batches` + `sources/media` 追加列、`asset_pool_v1` 迁移与备份、`SourceProvider` 抽象、Photos/WebDAV 元数据、分期 1A/1B/1C、代码改动清单、测试与回滚。

**为什么停**：设计稿写完，等待用户确认开始 1A（数据模型与迁移）；未改任何业务代码。

**下一个动作**：用户确认后按文档实现 1A：`db.rs` 建表/加列 + `migrations.rs` 回填 + 单测，不动现有行为。

**别踩**：`MEDIA_COLS` 列序不要动（`smart.rs` 按下标读列）；迁移前必须先 `VACUUM INTO` 备份；旧重复来源不自动删除。

**验证方式**：本次仅文档；后续实现按 `docs/PLAN-v0.3.1-asset-pool.md` 第九节命令。

**未提交的改动**：`docs/PLAN-v0.3.1-asset-pool.md`、`STATE.md`、`HANDOFF.md`。

## 2026-12-19 · Claude Code · 开发机（macOS）—— 发版 v0.2.9

**做到哪**：把 v0.2.8 之后的六项提交（`f1ec2ba` 工程护栏 / `3727b23` 标签 v1.1 / `aed14d5` 批量移出与按精选集浏览 / `f6dceb9` wanpack `--with-media` / `c76a514` ONNX 质量模型 / `0b50853` P2 体验打磨）连同 `82ad34c` 一起发版。

**版本与产物**
- 版本号四处同步 0.2.9：`package.json`、`package-lock.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`（`Cargo.lock` 自动跟随）；`CHANGELOG.md` 补 v0.2.8 与 v0.2.9。
- 发版提交 `f7b822d` `chore: 发布 v0.2.9`；tag `v0.2.9` 已推；GitHub Release Latest：https://github.com/sevenaaaaaaaaa/wanflow/releases/tag/v0.2.9
- 产物：`src-tauri/target/release/bundle/dmg/WanFlow_0.2.9_aarch64.dmg`，20,681,919 B（19.72 MiB），sha256 `f6c56933d90411a737346137daabddaddc01e5623bbd0c11288da0ae8e5ecb73`，未签名/未公证。
- `/Applications/WanFlow.app` 已替换为 0.2.9；旧 0.2.3 备份在 `/tmp/WanFlow-backup-0.2.3.app`。
- 验证：`npm run typecheck` / `npm run lint` / `npm run build` 通过；`cargo test` 96 passed / 0 failed / 2 ignored；CI（main）success。

**回滚**：发版有问题发 v0.2.10 修，不删 tag；本机回退 `mv /Applications/WanFlow.app /tmp/WanFlow-0.2.9-bad.app && mv /tmp/WanFlow-backup-0.2.3.app /Applications/WanFlow.app`；版本提交可 `git revert f7b822d`。

**未提交的改动**：无（`.mimosa/` 未跟踪，勿动）。

## 2026-11-23 · 收尾五项（v0.2.7）

**1. 导入写入失败不再冒充「未变化」**（`scanner.rs`）
`stmt.execute(...).unwrap_or(0)` 之后把 0 当成未变化 → 照片没入库却报「全部未变」。现在 `Counts` 加 `failed`，`ScanSummary` 加 `failed`，界面回执写「N 张没能入库」。测试用 SQLite 触发器 `RAISE(ABORT)` 让写入必失败，断言 `failed == 2 && unchanged == 0`。

**2. 导出清单不再静默**（`export.rs`）
`save_manifest` 改返回 `Result`；失败时写进 `ExportSummary.manifest_error` 并通过 `on_error` 告诉用户「照片已复制，但下次可能重复」。另加 `manifest_unreadable()`：目标目录里已有清单但解析失败时提示一次，避免把它当空清单继续导出。

**3. Esc 栈补齐**（`App.vue closeTop`）
`showWanpack` / `showFamily` 之前漏了，只能点 ✕。现在按「调色板 → 灯箱 → 重复/擂台 → 整库包 → 家人 → 智能精选 → …」顺序关闭。`ConfirmDialog` 与 SmartPanel 预览都在 capture 阶段拦截 Esc，不会被上层抢走。

**4. 搜索结果可点开**（`SmartPanel.vue`）
结果卡片从 `div` 改成 `button`（可 Tab、可回车），点击打开面板内预览：大图 + 文件名 + 拍摄时间 + 相似度，Esc 或点空白关闭。

**5. 容量清理**
- `wanpack::prune_backups(cache, 3)`：启动时只保留最近 3 份 `wanflow.db.bak-<ts>`（连同其 -wal/-shm），其他文件一律不碰；测试验证 5 份删 2 份、无关文件保留。
- `thumbs::gc_unreferenced(conn, dir, 86400)`：扫描收尾时清理「media 不再引用且超过 24 小时」的 .jpg；被引用的绝不删，太新的先留着（可能还在事务里）；取消的扫描不清理。

**验证**：`cargo test` 85 passed / 0 failed / 2 ignored；`npm run build` 通过；0.2.7 已安装并启动。

**别踩**
- 清理类操作只认自己命名出来的模式，别扩大成目录级删除。
- `gc_unreferenced` 的「24 小时」是新旧判据：扫描期间刚生成的缩略图不能被删，否则正在入库的照片会指向空文件。

## 2026-11-23 · P1 四项（v0.2.6）

**时间口径（最重要）**
- 事实：入库把 EXIF / 文件名 / 视频容器的「钟面时间」用 `and_utc()` 编码（`timefix.rs:54,173`）；`mtime` 兜底却存真实时刻。
- 显示侧以前用 `toLocaleString` / `getFullYear()` 按本地时区解读 → +08:00 下 EXIF 照片晚 8 小时、晚间照片跨天。
- 决定：统一为「库内 = 钟面时间按 UTC 编码」，改显示侧与 mtime 入库，不改历史数据。
  - `src/api.ts fmtTime`、`HistoryDrawer`、`Storyline`（parts/timeOf/sameCalDay/daySpan）全部用 UTC getter
  - `export.rs` `local_dt` → `wall_dt`（导出文件名 + 写回 EXIF 都按钟面）
  - `timefix.rs` 新增 `wall_clock_secs()`，mtime 兜底换算本地钟面再编码
  - `TimeModal` 的 `Date.UTC` 本来就是这个口径，未动
- 测试：`mtime` 断言改为「原值 + 本地偏移」；`export` 两个用例的时间戳由「靠本地跨日」改成显式的 10-05 00:00 UTC。

**其它三项**
- 危险按钮分档：`button.danger`（浅红底+描边，用于删除精选集/移除家人/解除来源）与 `button.negative`（只红字，用于可撤销的淘汰）。换库加 `askConfirm`——勾选框不等于确认。
- 读屏/键盘：网格 cell 加 `role="option"` + `aria-selected` + 文件名/状态/星数描述；悬停快捷按钮 `tabindex="-1"`（不进 Tab 序）；命令面板 `role="listbox"/"option"`；顶栏 6 个纯图标按钮补 `aria-label`；`--focus-ring` 改 `accent-ink` 实色。
- 智能面板：删掉读全局 `getScanStatus` 的轮询，改听 `clip://progress` / `clip://done` / `clip://error`（后端早就在发，前端一直没用）。

**顺带清的账**：SmartPanel 里遗留的紫色 `#a78bfa`、`rgba(99,102,241,…)`、`#fff` 全换成 token，该文件现在零硬编码颜色。

**别踩**
- 时间口径是**数据语义约定**，任何新的时间来源都必须先转成「本地钟面时间」再存，否则又会出现两种口径。
- 历史库（v0.2.5 及以前）里 mtime 兜底的那部分时间会按新口径早 8 小时；EXIF/文件名来源不受影响。当前机器库是空的，无影响。

**验证**：`cargo test` 80 passed / 0 failed / 2 ignored；`npm run build` 通过；0.2.6 已安装并启动。

## 2026-11-23 · P0 六项（v0.2.5）

**背景**：上一轮把可用性问题整理成 `docs/PLAN-usability-v0.2.4.md`，P0 是「不修就继续失去信任」的六件事。这一轮逐项做完。

**做完什么**
1. **长任务可取消**：`AppState` 加 `cancel_scan` / `cancel_analyze`（`Arc<AtomicBool>`）；`scanner::scan_core/ingest_paths/ingest_rows` 与分析各 pass 多一个 `should_stop: &dyn Fn() -> bool`，在块边界（扫描 64 张、分析 50 张）检查；新命令 `cancel_task(kind)`；收尾复位标志，避免下一轮一开就被当成已取消。取消时**跳过去重分组**（全表重算正是用户想逃离的），摘要带 `cancelled`。
   - 为什么不用「progress 返回 bool」：`progress` 同时被 `query_osxphotos` 与 `webdav::list_recursive` 复用，改返回类型会把两处签名一起拖下水；独立 `should_stop` 更小、语义更清楚。
   - 前端：`TaskProgress` 加「停止」按钮与「正在停止…」，`App.vue` 两个回调 + `scan://done` / `analyze://done` 区分「跑完」与「自己停的」。
2. **打包/恢复异步**：三个命令改 `async` + `spawn_blocking`，`State` 先取出 `cache_dir` 再 `drop(state)`（否则借用跨 await 不 Send）；`wanpack` 新增 `pack_with_progress` / `restore_with_progress` / `restore_to_pending_with_progress`，旧函数保留并转调空回调，测试无需改；阶段通过 `wanpack://progress` 推给界面。
3. **打包不再预删旧包**：原来 `overwrite` 时先 `remove_file(dest)` 再写；现在只做 `overwrite` 校验，写 `.partial` 成功后 `rename` 原子替换。
4. **换库备份保留 WAL**：旧库 `-wal` / `-shm` 以前直接删（备份缺最近提交）；现在改名成 `<backup>-wal` / `<backup>-shm`，备份自洽、打开时自动回放。
5. **启动不再闪退**：`db::init` 失败改为 `app.dialog().message(...).blocking_show()`，写明原因、库路径、两条出路，然后再返回 Err。
6. **导出不撑爆内存**：`copy_one` 先判断非 JPEG → 直接 `fs::copy` 流式；JPEG 才读内存改写 EXIF。

**验证**
- `cargo test`：80 passed / 0 failed / 2 ignored（新增 3 条：`cancel_stops_between_chunks_and_keeps_committed_work`、`failed_repack_keeps_old_package`、`swap_backup_keeps_wal_and_recent_commits`，另加 `video_is_copied_byte_identical_without_buffering`）。
- `npm run build`：通过。
- 已安装 0.2.5 到 `/Applications`（见收尾记录）。

**别踩**
- `should_stop` 必须在**块边界**检查，别放进 `par_iter` 里逐张检查：并行块中途退出会留下与其他块不一致的计数。
- 取消后 `dup_groups = None`，前端不要当成「没有重复」展示。
- `restore_to_pending` 的进度回调只是阶段提示，真正的失败仍靠 Result 返回，别用进度判断成功。

**回滚**：`git revert <本提交>`；已安装 App 回退 `/tmp/WanFlow.app.bak-*`。

## 2026-11-23 · 可用性第一波（v0.2.4）

**为什么做**：用户要求「重新复盘、规划、全面提升产品可用性」。先做了两份独立逐行审计（前端 17 个组件 + 样式；后端 21 个 .rs + 配置），
按「用户会卡住 / 丢数据 / 误解」排序，而不是按改动量。完整复盘与后续路线在 `docs/PLAN-usability-v0.2.4.md`。

**根因（四条，都有行号证据）**
1. 长任务只有「跑着」和「完成」：扫描里 8 处 `expect/unwrap`，panic 后 `finish_scan` 不执行 → `running` 永远 true → 之后导入全被拒。
2. 反馈被一个「带撤销按钮的 toast」承包：`showToast` 默认 `steps=1`，导入失败也挂撤销；导入成功反而零回执（前端从不监听 `scan://done`）。
3. 危险动作与普通动作同形：`取消`=删家人、`解除`=解绑来源、`删除`=解散精选集、`直接替换当前库`=复选框。
4. 错误态伪装正常态：`refresh()` 无 catch（读库失败→空库→欢迎页）、故事线重试把 MouseEvent 当 `silent`、`DupPanel` 失败永久「加载中」。

**本版改动**
- 新增 `src/errors.ts`：15 条规则把磁盘满/无权限/库被锁/模型未下载/网络/401/损坏包等翻成「人话 + 下一步」，9 个组件全部改走它（`String(e)` 残留 0）。
- 新增 `src/confirm.ts` + `src/components/ConfirmDialog.vue`：全局二次确认（Esc=取消、Enter=确认）；接入移除家人、解除来源、删除精选集。
- 新增 `src/components/TaskProgress.vue`：右下角进度卡（百分比 / N-总数 / 当前文件 / 已用时间）；分析进度改真实 `done/total`（原来是固定 30% 假动画）。
- `App.vue`：`showToast` 默认步数改 0；监听 `scan://done` 与 `analyze://done` 载荷做「导入/分析完成回执」；`refresh()` 加 catch + 顶部红条重试；分析点击即乐观置 running；接 `@reset-filters`。
- `PhotoGrid.vue`：空结果加「显示全部照片」，一键清筛选/标签/只看重复。
- `FamilyPanel.vue`：去掉打开面板即全库扫脸（改为只读 `familyClusters`）；成员按钮「取消」→「移除」+ 确认。
- `styles.css` / `tokens.css`：新增 `--on-dark` token；`.cellbtn` 与缩略图角标改用它（修亮色下深底深字看不见，顺带清掉一处历史 hex）。
- `Storyline.vue`：`@click="load"` → `@click="load()"`（重试永久无效的成因）。
- `commands.rs`：抽出 `run_guarded()`，`with_scan_conn` 与分析任务都过它；panic 一律变成 Err → 一定走 `finish_scan`/`finish_analyze` 收尾，并给「可以重试」的人话提示。新增 4 条回归测试（含 `guarded_turns_panic_into_error`）。

**验证**
- `cargo check`：通过（41.97s，零 error）。
- `cargo test`：见本次收尾记录（新增 4 条 guard 测试）。
- `npm run build`：通过（CSS 77.79 kB / gzip 13.77；JS 225.87 kB / gzip 81.42）。

**没做 / 已知**
- 长任务仍不可取消（下一版 P0：`AtomicBool` + 每 64 张检查 + 进度卡「停止」）。
- 打包/恢复仍是同步命令（主线程冻结）、重打包先删旧包、换库备份漏 WAL、导出大视频整文件读内存 —— 均已进 `PLAN-usability-v0.2.4.md` P0。
- **时间语义待决**：入库把「本地钟面时间」当 UTC 存（`timefix.rs:54,173`），显示/分组按本地时区解读（`api.ts:476`、`Storyline.vue:150`），+08:00 下会偏 8 小时、晚间照片可能跨天。`TimeModal` 用 `Date.UTC` 与入库约定一致，不是 bug。修它要动全库显示口径与导出 EXIF 写回，属用户可见变化，本轮只记录不擅自改。

**回滚**：`git revert <本提交>`；已安装 App 可回退 `/tmp/WanFlow.app.bak-*`。

# HANDOFF.md —— 交接记录（只追加，不改写）

> 每次停下（收工、换设备、换 agent）就在这里追加一段。最新的一段放最前面。
> 目的：接手的人不用问任何人，就知道"上一个人为什么停在这"。

---

## 交接模板（复制这段到最上面）

```
### 2026-MM-DD HH:mm · <agent 名> · <设备>

**做到哪**：<一句话，具体到文件和功能，不要写"做了一半">

**为什么停**：<完成 / 等确认 / 卡在报错 / 时间到>

**下一个动作**：<下一个人第一件事做什么，精确到命令或文件>

**别踩**：<这次踩过的坑，一条一行；没有就写"无">

**验证方式**：<怎么确认这次改动是好的，给命令>

**未提交的改动**：<有就列出文件；没有写"无">
```

---

## 2026-10-25 · 建立模板

**做到哪**：初始化 `AGENTS.md` / `STATE.md` / `HANDOFF.md` 三个文件。

**为什么停**：模板建好，等接入具体项目。

**下一个动作**：`bash install.sh /path/to/project`，然后填 `AGENTS.md` 的技术栈表和 `STATE.md` 的一句话现状。

**别踩**：项目里若已有 `CLAUDE.md`，脚本不会覆盖它 —— 要手动把两者的内容合并，或者把原有内容并进 `AGENTS.md` 再建软链。

**验证方式**：`git status` 应只多出这三个文件 + `.gitignore` 的一行。

**未提交的改动**：无。


---

## 2026-11-04 · DSH / lead —— 精选集导出（M6 的第一块）

**做到哪**：`src-tauri/src/export.rs` 从零实现「导出精选集」并接进 UI：`export_preview`（dry-run）/ `export_apply`（spawn_blocking + `export://progress|done|error`）/ `export_status`。
- 范围：`album`（精选集）/ `keeps`（所有保留）/ `selection`（当前选中）；可含/不含视频。
- 目录结构：`flat` / `year` / `month` / `album`；命名模板占位符 `{date}{time}{yyyy}{mm}{dd}{album}{seq:NN}{orig}{stars}`，文件名非法字符替换、`..` 压平、重名加序号、跨文件重名去重。
- 元数据：默认逐字节复制；`strip_metadata` 删 JPEG APP1/Exif（含 GPS）；`rewrite_time` 就地改写 `0x0132/0x9003/0x9004`（仅 type=2、count=20 的项），非 JPEG 原样复制并在 note 里标注。
- 幂等：目标目录写 `.wanflow-export.json` 清单（src→dest），重复运行直接跳过，不会造 `_2/_3`。
- 安全：`dest_inside_sources()` 拒绝把导出目录放进任一来源根目录；原图只 `fs::read`，从不写入。
- 前端：`src/components/ExportModal.vue`（范围/目录/布局/模板/复选框 + dry-run 表格 + 进度条），`src/api.ts` 增 4 个类型 + 3 个方法，`src/App.vue` 顶栏「导出」按钮 + 挂载 + toast。
- 测试：新增 10 个（含端到端 `plan_and_execute_copies_without_touching_source`、`refuses_dest_inside_source_dir`），全库 40 个全绿。

**为什么停**：功能完成且 `cargo test` / `npm run build` 通过；GUI 里的人工点选验收还没做（需要 `npm run tauri dev`）。

**下一个动作**：`npm run tauri dev`，选几张照片 → 顶栏「导出」→ 选目录 → 预览 → 导出；确认进度条、`.wanflow-export.json` 生成、再导一次全部跳过。

**别踩**：
- `render_name` 的 `{seq:04}` 必须用 `expand_seq()` 处理，若只在 `pairs` 里放 `{seq}`，模板会原样残留占位符。
- 导出幂等不能只靠"目标同大小"判断：剥离 EXIF 后副本比原图小，会把每次重跑都当冲突。清单文件才是准的。
- `export_apply` 里必须自开 `db::init(&cache.join("wanflow.db"))`（不能用 `State` 的连接，跨线程）。

**验证方式**：
```bash
cd /Users/seveno/WanFlow/src-tauri && cargo test            # 40 passed
cd /Users/seveno/WanFlow && npm run build                    # ✓ built
```

**未提交的改动**：本次提交前无（提交后 `git status` 应为干净）。

---

## 2026-11-04 · DSH / lead —— 交互重构（Litmus 风格）+ 视觉修正

**用户诉求**：「目前就是交互太差了，你可以学学 litmus 的设计」，随后追加「审美太差」。

**做了什么**（两个提交，均已推送）：
- `7637298` `feat: 交互重构（Litmus 风格视觉 + 键盘优先挑图 + 命令面板 + 浮动 Dock）`
  - 新增 `src/tokens.css`：oklch token 体系（表面五级/文字四级/语义四色/圆角五档/动效五档/玻璃与投影），暗色默认 + `[data-theme="light"]`。
  - 重写 `src/styles.css`（约 20KB）：顶栏、分段控件、网格 cell、浮动 Dock 动作栏、命令面板、灯箱、弹窗、撤销 toast；保留旧 token 别名让未改动的组件不破。
  - 新增 `src/components/CommandPalette.vue`（⌘K / `/`，↑↓↵esc，分组 + 快捷键列）、`src/components/Icon.vue`（16 网格线性图标）、`src/types.ts`（`Cmd` 接口）。
  - 重写 `PhotoGrid.vue`：虚拟网格 + `focusIdx/anchor`，方向键/Home/End/PageUp/PageDown 移动，Shift 扩选，Space 切换选中，P/X/U 判定，0-5 加星，Enter 开灯箱；悬停出 留/弃/星 快捷按钮。
  - `App.vue`：底栏有选区时变动作栏（N 张选中 / 保留 / 待定 / 淘汰 / 1-5 星 / 修正时间 / 导出 / 取消），无选区时显示统计 + 快捷键提示；全局 `closeTop()` 统一 Esc 关浮层栈；主题写 `localStorage("wanflow-theme")`。
- `c480864` `style: 提高浅色主题对比度、状态角标改为语义色点 + 实心胶囊、分段控件加容器`

**踩过的坑**：
- 浮层"点一下就消失"：遮罩用 `@click.self` 时，打开浮层的同一次 mousedown→click 会落到刚挂载的遮罩上。全部 8 个浮层改成 `@mousedown.self` 才对。
- `<script setup>` 里不能 `export interface`，共享类型放 `src/types.ts`。
- 前端仍无 `vue-tsc`：`npx tsc --noEmit` 会报 `Cannot find module './App.vue'`，属既有问题。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build     # ✓ built，css 27.07 kB / js 136.69 kB
```
GUI 手测（`npm run tauri dev`）：30 张真实照片的演示库，⌘K 面板开合、方向键移动、点选后 Dock 变动作栏、状态角标显示均正常。

**下一个动作**：按用户对审美的进一步意见继续调（候选：网格改瀑布流保留原始比例 / 顶栏收纳 / 空状态重做）。

**别踩**：`applyTheme()` 在 `onMounted` 会覆盖临时设置的 `documentElement.dataset.theme`，临时预览主题要在 setTimeout 里再设，或直接改 `localStorage`。

---

## 2026-11-05 · DSH / lead —— 故事线：一天一页，定量显影

**用户诉求**：「你的交互还不够创新，视觉有点提升了，但是不够创新」。

**核心动作**：不再优化"逐张判定"，改成新的心智模型——**一天一页，给这一页定量显影**。
- 左栏是时间轴（按月份分组、圆点大小=当天张数、当前日高亮），中栏是当天的"相册页"，右栏是"精选册"（已显影的 mini 页堆叠）。
- 页面不是固定拼图：用「这一页，留几张？」的刻度尺（1–6，可点可拖，也能按 1–6 / ←→）决定当天保留数量，系统按 星级×14 + 清晰度×0.7 + 连拍最佳 + 时间置信度 自动排一页；页面会随张数变成 1/2/3/4/5/6 张的不同版式。
- 不满意自动选择：点页内照片「换掉」＝移出并自动补位；点胶片帧＝加入/移出；**把胶片帧拖进页面**＝钉住这张并抬预算（webview 里 dataTransfer 可能失效，已用 dragstart 记下的 id 兜底）。
- Enter / 「显影」→ 快门白闪 → 页面飞进右侧精选册 → 自动翻到下一天；X 跳过当天；R 重置人工选择。
- 精选册与撤销一致：册页不是本地记账，而是 `kept` 重新按天分组得出；只显示本轮显影过的天（localStorage `wanflow-developed-days`），历史 keep 不会冒充本轮成果。⌘Z/⇧⌘Z 可整组撤销/重做一次显影。
- 新增 Rust 命令 `develop_page(keep_ids, rest_ids)`：单事务写一次 action + 批量 verdicts。原因：原来两次 `set_decision` 是两个撤销批次，⌘Z 只回滚一半；且 `redo_last` 的 SQL 无法按组重做。
- 细节：双纸堆叠（下层纸旋转 -0.9°）、翻页 3D 动画（440ms，尊重 reduced-motion）、顶栏 toast（不挡页眉）、浏览器演示库（`src/dev/mock.ts`，仅 DEV 且无 Tauri 时启用）。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build     # ✓ built，css 46.26 kB / js 162.80 kB
cd /Users/seveno/WanFlow/src-tauri && cargo test   # 40 passed; 0 failed
```
CDP 实测（1440×900，headless）：初始 10 天 / 15 张待挑；显影后 9 天、精选册 18 张、页码 04、toast「显影 4 张 · 其余 11 张转待定」；⌘Z 回到 10 天 / 14 张 / 第 1 页，⇧⌘Z 再回到 9 天 / 18 张 / 第 4 页。拖拽测试：页面首图 = 拖入那张（first=true）。网格视图回归：30 个 cell、Dock、排序均在。

**踩过的坑**：
- `.spread` 和 `.paper-under` **都要** `grid-area:1/1`，只给下层纸设会让正页被自动排到第二行，整页塌下去。
- 合成 `DragEvent` 时 `dataTransfer.getData` 可能为空；必须用 dragstart 记录的 `dragId` 兜底，否则真实拖拽也可能受 webview 影响。
- 全局裸 button 规则曾用 5 个 `:not` 把特异性抬到 0,5,1，压过 scoped 样式（.frame 被压成 30px）；已改成 `:where(...)` 降为 0。
- 显影必须是**一个** action，否则撤销只能撤一半。

**下一个动作**：`npm run tauri dev` 用真实库试用 ⌘1 故事线；再按反馈调"张数刻度"和"换掉"的手感。

**回滚**：`git revert 0072d5a`。

---

## 2026-11-05 · DSH / lead —— 去特效：单张纸 + 摄影感演示图

**用户诉求**：「照片的魔法特效、堆叠特效不太好」。

**判断**：功能没坏，坏在两种"假"：
1) 演示照片像插画（高饱和渐变 + 发光大球 + 山），不是照片；
2) 页面像舞台道具（纸下再垫一张旋转的纸、精选册 mini 页歪着、显影后整页飞向右侧、快门白光）。

**做了什么**（提交 `de37a90`）：
- `src/components/Storyline.vue`：删除 `.paper-under` 与整段 CSS，页面只留一张纸（内高光 + 两层柔和投影）；`pageTurn` 改为 260ms 淡入 + 上移 7px（去掉 rotateY / transform-origin）；显影从"飞进精选册"改为淡出 220ms 后重读；删除 `.shutter` 白闪；精选册 mini 页去掉 `--rot` 旋转与弹跳，ghost page 也不再倾斜。显影成功后仍走原子命令 `develop_page`，⌘Z/⇧⌘Z 整组撤销/重做不变。
- `src/dev/mock.ts`：重写 `photo()` 为 5 个摄影场景（暮色山脊 / 夜色散景 / 窗边逆光 / 海面薄雾 / 林间散景），每场景 2 个配色变体；seeded PRNG 固定构图，统一 110 颗颗粒 + 暗角。窗景有窗棂、窗台、锚在左下角的前景失焦绿植；林景有树冠阴影与两侧柔边树干。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build   # ✓ 52 modules，css 45.40 kB / js 162.63 kB
node /tmp/wf-look.mjs                        # CDP 1440×900
```
- 初始：10 天 / 15 张 / 4 槽 / 0 mini / 无 shutter / 无 paper-under；点显影后 9 天、1 mini、toast「显影 4 张 · 其余 11 张转待定」。
- 截图：/tmp/wf-look1.png（页面）、/tmp/wf-look2.png（显影后）；单张样片 /tmp/wf-forest.png、/tmp/wf-one-2.png（窗景）。
- 生产构建里 mock 被 `import.meta.env.PROD` 短路并 tree-shake，所以改演示图不会改 bundle hash（属预期，不是没生效）。

**踩过的坑**：
- 暗背景上叠 4% 平涂大椭圆会露出硬边，像镜头污渍；改成"树冠渐变 + 柔边树干"。
- 窗景只有竖向帘影会像白墙；加窗棂/窗台/前景绿植后，才读得出是室内。
- `git add -A` 依旧禁用；本轮只提交 `src/components/Storyline.vue` 与 `src/dev/mock.ts`。

**下一个动作**：`npm run tauri dev` 用真实照片看故事线。如果仍觉得"不够创新"，下一刀建议动信息架构（按人/地点/事件成页，而不是日期），不要再加动效。

**补记（同日）**：CDP 回归发现撤销显影后精选册页还在（`kept` 回退到 14 张，但 `developedDays` 只记了日期，页仍按当天历史 keep 渲染）。改成 `Record<dayKey, keepId[]>`：显影时记下这一页的 ids，精选册只显示「这些 ids 现在仍是 keep」的页；撤销后自然消失，重做后自动回来。旧 localStorage 数组自动迁移。复测 START 10 天/0 mini → 显影 9 天/1 mini/18 张 → ⌘Z 10 天/**0 mini**/14 张 → ⇧⌘Z 9 天/1 mini/18 张。

**回滚**：`git revert de37a90`。

---

## 2026-11-05 · DSH / lead —— 入口与上手引导：先玩一页，再谈几千张

**用户诉求**：「不够亮眼是因为交互和入口没有什么创新，没有引导用户用起来」。

**判断**：不是再加动效，而是三处断点：
1) 空状态只有一句说明 + 一个按钮，第一次打开看不出产品长什么样；
2) 有库以后顶栏 4 个平级动作（分析 / 精选 / 导入 / 命令），用户不知道下一步该点哪个；
3) 进了故事线也没有"跟着做一遍"的路径，键盘提示对新人等于没有。

**做了什么**（提交 `3ab32be`）：
- 空状态（`EmptyState.vue`）整页重写：左边一句话定位 + 两个并列入口（本地文件夹 / 照片图库），右边是**真能玩的一页**——点 1–6 改张数、版式跟着变、按「显影」出现"收进精选册"印章、可再玩一次；底部三步流程（导入 → 一天一页 → 显影）。入口点击直接打开对应 tab（`ImportModal` 增加 `initialTab`，App 用 `pickAndScan(kind)`）。
- 顶栏（`App.vue` + `styles.css`）：品牌旁只留一个动作入口「**继续整理 N 张**」（dot + 计数），没有待挑时变「去精选」并置灰；从网格点它会切回故事线；帮助按钮 `?` 重放引导。
- 跟随式引导（`Storyline.vue`）：4 步 spotlight（左边是日子 / 中间是这一页 / 决定留几张 / 按显影收工），Teleport 到 body，box-shadow 挖洞 + 240ms 位置过渡，卡片随焦点上下切换。关键不是"下一步"，而是**做一步自动前进**：点一天 → 第 2 步；改张数 → 第 3 步；按显影 → 结束。Esc / 先不看写 `wanflow-storyline-tour=done`；`?` 或顶栏帮助可重放；≤920px 时间轴隐藏时自动从第 2 步开始。
- `Icon.vue` 补 cloud/chat；`ImportModal` 的 tab 用图标而不是 emoji；`mock.ts` 加 `?empty` 空库演示（仅 DEV）。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build   # ✓ 53 modules，css 56.34 kB / js 173.30 kB
```
- 空状态 1440×900：doors=2、ticks=6、ph=4；点第 5 刻度 → 5 张；点显影 → 印章「收进精选册 / 这一页·5 张 / 再玩一次」；两个 door 分别打开「本地文件夹」「照片图库」tab。
- tour：自动开第 1 步 ring[4,48,194,860]；点一天 → 第 2 步 ring[304,146,773,584]；点下一步 → 第 3 步 ring[194,707,994,58]；点刻度 → 第 4 步 ring[995,707,107,58]；点显影 → 关闭且 done=done、days=9；按 `?` 重新开第 1 步；console error 0。
- CTA：正常库显示「继续整理 136」；切网格后点它回到故事线 10 天。

**踩过的坑**：
- 点"当前这一天"时 `activeIdx` 不变，`watch(activeIdx)` 不触发；必须在 `jump()` 里对 same-day 单独 `advanceTour()`。
- 只 `watch(currentBudget)` 时，点当前已选中的刻度不会前进；改成在 `setBudget()` 末尾判断 `tourStep===2`。
- 空状态显影层最初用 93% 米色整页盖住照片，像报错；改成 55% 纸色 + blur，只留中间印章卡。

**下一个动作**：`npm run tauri dev` 首次进入看引导是否自动出现（真实库 localStorage 可能已有旧 key）；然后按用户反馈决定是继续磨入口，还是回到"按人/地点/事件成页"的信息架构。

**回滚**：`git revert 3ab32be`。


---

## 2026-11-05 · DSH / lead —— 故事线视觉重做：把「一天一页」做成一张真正的相纸

**用户诉求**：把当前页面做到获奖级视觉（Awwwards / Webby / FWA 基准），按 typography / whitespace / hierarchy / color / motion / micro_interaction / responsive / originality 八维自查迭代，有 gap 就继续 patch。

**判断**：旧的表格布局信息都对，但"像后台表格"不像暗房。这一轮不加功能、不改逻辑，只换表达语言：
- **排版三分**：展示层用衬线（New York / 宋体）——大日期 58–76px、纸面落款、精选册标题；元数据用等宽 8.5–10px（页码、时长、页脚）；正文仍用 Albert Sans。三级字号从此各有职责。
- **相纸**：暖米白 `--paper: oklch(97% .021 88)` + 180px feTurbulence 纤维 + 四角印刷角标 + 灯箱暖光 + 接触阴影；照片衬在纸上，而不是浮在暗底。
- **显影**：照片载入 860ms 从 `blur(11px) saturate(.32)` 显到清晰，按 70ms 递增；按「显影」时纸面轻微收缩 + 中央白光 300ms，然后翻页。
- **底片条**：96×70 缩略、左下角编号、选中绿环、拖拽时整条变暗、被拖那张反亮；右栏空册改成一张微微歪着的纸（-0.7°），显影后逐页叠上（±0.5° 交替）。
- **窄屏**：≤920px 左侧时间轴收成顶部横滑「日签」（日期 + 周几 + 张数），不从功能上消失；≤760 compose 换行；≤560 再收元数据。

**改了什么**（提交 `d5e19d2`，3 个文件 +615/−272）：
- `src/tokens.css`：新增 `--fs-6/--fs-7/--fs-day`、`--font-display`、一整套纸感变量；`--text-4` 暗色 61.5%→67%、亮色 57%→49%（10–11px 小字过 4.5:1）。
- `src/styles.css`：字标改衬线（Flow 斜体绿）；「继续整理」从实心绿改描边（让「显影」成为页面唯一实心绿）；容量 chip 改等宽仪表字；顶栏在 1000/900/640 三档依次收起文案/容量/次要入口（修 768 中文逐字换行）。
- `src/components/Storyline.vue`：模板加 `.day-rail`（窄屏日签）、`.day-sub`、`.pagemark`、`.ticks-wrap`、`.f-no`、`.ghost-mark`；样式重写页眉/相纸/compose/底片条/精选册/引导卡；`prefers-reduced-motion` 下全部停用。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build   # ✓ exit 0，53 modules，css 66.77 kB / js 174.07 kB，724ms
```
- 1440×900（/tmp/wanflow-final4.png）：大日期 05 + 页眉横线 + 700×525 相纸；compose 距纸底约 22px；右册 ghost 居中。
- 1024（/tmp/wanflow-1024.png）：右册让位，页眉出现「已显影 0」。
- 768（/tmp/wanflow-768b.png）：顶栏不再逐字换行；日签横滑正常；`scrollHeight=900`，无纵向溢出。
- 引导态（/tmp/wanflow-tour.png）：卡片与页面同一套相纸语言。
- `git status` 提交前只有这 3 个文件；提交后 clean。

**已知小债**：
- 组件里仍有若干裸 px 字号（9.5/8.5/10），与 tokens.css「禁止裸 px 字号」的约定不完全一致；下一轮可加 `--fs-0` 统一收口。
- 相纸在真实照片下的白平衡/密度/颗粒强度还没校（DEV 样片是灰调 SVG）。

**下一个动作**：`npm run tauri dev` 用真实照片看这一版；如果「纸」的比喻成立，再把成页逻辑从日期扩到事件/地点/人。

**回滚**：`git revert d5e19d2`。


---

## 2026-11-05 · 故事线支持按事件成页（纯前端）

**判断**：日期是线性的，「地点 / 人」不是——它们必须先当筛子再分页；能直接当「页」的只有**事件**。而事件不需要新数据：effTime 已经在库里。所以先把成页单位从日历天扩成「一段连续拍摄」，成页逻辑重构但不碰 Rust / DB / 原图。

**改动**：
- `src/components/Storyline.vue`
  - `Day` / `Page` 增加 `endTs`（这一页最后一张的时间）；新增 `groupByDay(list)` 与 `groupByEvent(list)`：升序扫描，相邻两张间隔 > 6 小时（`EVENT_GAP_SEC = 6 * 3600`）就断开，跨午夜连续拍自然合并；key = `evt-<首张 id>`。`days` 按 `groupMode`（localStorage `wanflow-group-mode`）从两者里取。
  - 精选册改记「显影时的页」而不是日期：新 key `wanflow-developed-pages`（`{ ids, ts, endTs, mode }`），旧 `wanflow-developed-days` 一次性迁移；`rememberPage(page, ids)` 写入，新页完整覆盖旧页时把旧页换掉，避免同一批照片在册子里出现两次；`developed` 只在 ids 全部仍是 keep 时显示（⌘Z/⌘⇧Z 同步）。
  - 文案与层级：左栏加 `.group-switch`（按天 / 按事件，aria-pressed）；事件模式下时间线每行显示开始时间 `HH:MM`（同一天可有多段）；页头副标题给 `spanLine`（同日 `18:17 – 18:40`，跨日 `10/31 23:28 → 11/01 00:08 · 2 天`）；纸脚/册子标签走 `pageLabel`（同日「M 月 D 日」，跨日「M/D – M/D」）；「这一天/天」按模式切「这一段/段」；切换时以当前页起点为锚，不跳页。
  - 窄屏（≤920px）时间线隐藏时，日签行左侧加 `.rail-switch`（sticky），成页方式仍可切。
  - 顺手修窄屏相纸溢出：≤920 纸宽改 `min(100%, calc((100vh - 440px) * 1.3333))`，之前 `width:100%` 会压到 compose。
- `src/dev/mock.ts`（仅演示库）：把 ago=1 / ago=10 两天拆成上午 + 傍晚两场，ago=5 改成 23:20 起拍、跨过午夜（23:28 → 00:08），用来肉眼验证「按天拆两行 / 按事件仍一段」。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build   # ✓ exit 0，53 modules，css 68.17 kB / js 177.92 kB，761ms
```
- 1440×900 按天（/tmp/wanflow-day-final.png）：11 天，左栏开关「按天」选中，其余与相纸版一致。
- 1440×900 按事件（/tmp/wanflow-event-final.png）：12 个事件；10/31 23:28 → 11/01 00:08 · 2 天（跨午夜合并成一段）；纸脚「10/31 – 11/01 · 2 天」。
- 768×900（/tmp/wanflow-768-event2.png）：日签行左侧「按天/按事件」可切；相纸、compose、胶片条不再互相压；`scrollHeight=900`，无纵向溢出。
- 交互实测：显影跨午夜那段 → 精选册 mini 显示「10/31 – 11/01 · 2 张」，事件数 12→11、已显影 1/12 段；⌘Z 后册子清空、事件回到 12；⌘⇧Z 后册子与标签都回来。
- 切模式不跳页：11/05 事件页 → 按天仍是 11/05；10/31 23:28 事件 → 按天仍是 10/31。

**已知**：
- 6 小时阈值是拍的脑袋：真实库里「出门一天」可能超过 6 小时导致断成两段，等真实数据反馈再调。
- 精选册只保证「新页完整覆盖旧页」时去重；两页部分重叠（把别页照片拖进来后各自显影）仍可能同一张照片出现在两页。
- 演示库时间被改过（两场日 + 跨午夜夜拍），真实库不受影响。

**回滚**：`git revert <feat sha>`（mock 与 Storyline 在同一个 feat 提交里，一起退回按天逻辑）。

## 2026-11-05 · 事件边界加设备维度（2–6h 换设备即断开）

**判断**：6 小时一刀切会把「下午出门一趟、傍晚回家」并成一段，也会把「同一场拍摄里换机位」拆开。回头查了数据面：media 表（`src-tauri/src/db.rs:12-30`）没有 GPS、没有相机 Make/Model；`src-tauri/src/timefix.rs:42-53` 只读 DateTimeOriginal/DateTime；phash 已入库（`src-tauri/src/phash.rs:1-20`）但 `MEDIA_COLS`（`src-tauri/src/commands.rs:641-645`）没 SELECT 出来；CLIP 只做语义搜索、没有嵌入表。所以这轮只做「不新增数据也能判」的那一维：**文件名前缀当设备指纹**（IMG_/PXL_/Screenshot_）。地点、内容相似性等真有数据了再上。

**改动**（纯前端）：
- `src/components/Storyline.vue`：`EVENT_GAP_MAX = 6h`、`EVENT_GAP_MIN = 2h`；`filePrefix()` 取文件名前缀小写；`isSessionBreak(prev,next)`：同连拍组 → 不拆；> 6h → 拆；≤ 2h → 不拆；2–6h 之间 **前缀变了才拆**。toast/按钮 title 同步新规则。
- `src/dev/mock.ts`：新增 `DEVICE_DAY = 3`（11/02）下午换成安卓机拍（PXL_ 前缀、14:09 起）；并修了一个演示数据的坑——连拍组原本会跨设备边界，导致「同连拍组永不拆」把设备断点吃掉，现在换设备时重置连拍组。

**验证**：
```bash
cd /Users/seveno/WanFlow && npm run build   # ✓ exit 0，53 modules，css 68.17 kB / js 178.37 kB，756ms
```
- 1440×900 按天（/tmp/wanflow-device-day.png）：11 天，11/02 仍是 19 张一行。
- 1440×900 按事件（/tmp/wanflow-device-event.png）：13 个事件，11/02 拆成 18:22（11 张）与 14:09（8 张）；toast 文案已是「超过 6 小时断开；2–6 小时间换了设备也断开」。
- 页面内取数核对：`api.listMedia({})` 159 张里 PXL_ 前缀 9 张；分组边界对的 burstGroup 均为 null、间隔 14588s（4h03m）→ 前缀不同 → 拆开。
- 中间用 `window.__dbg` 临时打点定位到「连拍组跨设备」这个真因，验证完已删除，构建产物无残留。

**已知**：
- 前缀只是设备指纹的粗代理：同机不同 App、微信保存图、改名后导出都会让前缀漂移；真相机型号要加 Rust/DB 列（Make/Model）才准。
- 6h / 2h 两个阈值仍是拍的；地点（GPS）与内容相似性（需持久化 CLIP 嵌入）都没数据。

**回滚**：`git revert <feat sha>`（Storyline + mock 同一提交，退回纯 6h 逻辑）。

## 2026-11-05 · 场景聚类引擎 + 事件层「设备拆分」纠错

**判断**：
- 上一轮的设备前缀拆分与产品北极星冲突：家人用不同手机拍同一幕，间隔落在 2–6h 时会被强行拆开。设备只能当弱证据，不能当断开规则；事件层回退为纯 6h 间隔。
- 「同一天、跨设备、同场景」只能靠内容。第一步落引擎：`src-tauri/src/scene.rs` 纯函数 `cluster`，同场景 = 相邻间隔 ≤ 90min 且与场景质心余弦 ≥ 0.82，且整段跨度 ≤ 6h；任一侧无 embedding 时退回更严的 30min 时间判断。跨午夜连续拍摄自然并成一段（只看间隔/跨度，不强制按日历天切）。
- 场景键 = 场景首张 media id，重算稳定；结果写 `media.scene_group`，可随时重算，不动原图。

**改动**：
- 新增 `src-tauri/src/scene.rs`：`SceneItem{id,ts,emb}`、`SceneParams`（90min / 6h / 0.82 / 30min）、`cluster`、`rebuild`（事务内重算并写 `scene_group`，返回 `scenes/images/withEmb/missingEmb/changed`）、`rebuild_scenes` 命令；13 个单测覆盖合并 / 内容断开 / 间隔 / 跨度 / 跨午夜 / 次日 / 无 emb / 维度不一致 / 乱序确定性 / 落库幂等 / 旧值清理。
- `clip.rs`：`vec_to_blob` / `blob_to_vec` 从 `smart.rs` 提出来（embedding 落库格式单一来源）；`smart.rs` 改为引用。
- `db.rs`：`ensure_columns` 增 `scene_group`，加 `idx_media_scene`。
- `lib.rs`：注册 `scene::rebuild_scenes`（第 34 个命令）。
- `Storyline.vue` / `mock.ts`：移除 `EVENT_GAP_MIN`、`filePrefix`、设备前缀判断与安卓演示日；toast / title 文案同步；事件边界只剩 6h 与「同连拍组不拆」。

**验证**：
```bash
cd /Users/seveno/WanFlow/src-tauri && cargo test   # ✓ 53 passed（原 40 + 场景 13）
cd /Users/seveno/WanFlow && npm run build          # ✓ exit 0，53 modules，css 68.17 kB / js 178.06 kB，716ms
```
- 浏览器 1440×900（/tmp/wanflow-event-no-device.png）：按事件 13 → **12 段**，11/02 由 18:22 + 14:09 两段并回 `18:08` 一段 19 张；按天仍 11 天；toast 已是「超过 6 小时断开；跨午夜连续拍仍算一段。换手机不会断开。」
- 场景落库路径用内存 SQLite 测过：4 张分两场景、`scene_group` 写入 1/1/3/3、重复 rebuild `changed=0`、旧场景值被清空。

**已知 / 风险**：
- 真实库（`~/Library/Caches/com.wanflow.app/wanflow.db`）30 行、`emb` 0/30、CLIP 模型未下载（需 `clip-vit-b32-q8.onnx` + tokenizer，约 150 MB）→ 0.82 / 90min / 6h 都还没有真实照片校准；这批还是合成测试图。
- `scene_group` 尚未暴露给 `MediaItem`，故事线还没有「按场景」——接 UI 前，这个引擎在应用里不可见。
- CLIP ViT-B/32 对「同场景不同角度」的分辨力是最大未验证风险；若阈值分不开，需要换更大模型或补 phash / 地点信号。
- `rebuild` 清理旧场景值用 `json_each`（SQLite JSON1，bundled 版本内置，测试已通过）。

**回滚**：`git revert 84768ae a056b65`（先退事件层修复，再退引擎；`scene_group` 列留在库里不影响旧代码）。

## 2026-11-05 · 故事线「按场景」接入（第 2 步：UI）

**做到哪**：2893e41。故事线第三种成页「按场景」接上 Rust 的 `scene_group`，无索引时安静回退事件，左栏给「重建场景」入口（桌面 + ≤920 窄屏日签带「重建」）。
- 后端：`src-tauri/src/commands.rs:517` MediaItem 增 `scene_group: Option<i64>`；`:639` `r.get(20)`；`:644-648` MEDIA_COLS 末尾追加 `m.scene_group`；`src-tauri/src/smart.rs:495` 的 `ScoredMedia.score` 下标 20→21（按位置读列，必须跟着挪）。
- 前端类型：`src/api.ts` MediaItem / ScoredMedia 增 `sceneGroup: number | null`，新增 `RebuildScenesStats` 与 `api.rebuildScenes()`。
- `src/components/Storyline.vue`：`type GroupMode = "day" | "event" | "scene"`；`:212` `sceneReady`；`:213` `groupByScene`（`scene_group` 非空按 `sc-<id>` 分桶、不要求时间相邻；为空的照片按 6h 事件间隔兜底成 `nul-<首张 id>` 桶，保证一张不丢）；`:244` `days` 三选一；`:310` `setGroupMode`（无索引 → toast「还没有场景索引…」并留在事件模式）；`:322` `rebuildScenes()`（防重入 → `api.rebuildScenes()` → `load(true)` → toast 场数/张数/缺向量张数）；`load()` 里若停在 scene 但索引没了，静默退回 event 并写 localStorage。
- 模板：桌面 `group-switch` 第三个「按场景」+`.group-tools`（重建场景 / 已建场景|未建索引，Storyline.vue:807 起）；窄屏 `.rail-switch` 三按钮 + `.rail-rebuild`（:847）；页头副标题与行内时间改为「非按天」都显示（:867）。
- `src/dev/mock.ts`：`PAUSE_DAYS`（11/02、11/03 中途停 2.4h：事件不断、场景断）；`assignSceneGroups()` 按自然日 + 相邻 ≤90min 赋键，重建按钮在演示库里真的重算；`?scene=off` 启动时不建键，用来验收「未建索引 → 重建」路径。

**为什么停**：本步完成并自测通过。真实库（emb 0/30、CLIP 模型未下载）的端到端与阈值校准是下一步，不混在这个提交里。

**下一个动作**：下载 CLIP 模型（`~/Library/Caches/com.wanflow.app/models`，约 150MB）→ 智能精选里建索引 → 故事线「重建场景」→ 人工核对三项验收（跨设备同场景合并 ≥80%、异场景误并 ≤10%、单日场景数与人工差 ≤20%）。

**别踩**：
- 往 `MEDIA_COLS` 加列后，`src-tauri/src/smart.rs` 里所有按下标读列的地方都要跟着挪，否则分数静默错位；这次 `score` 从 20 改 21。
- 场景按 `scene_group` 分桶**不要求时间相邻**（真实场景可能跨午夜）；演示库按自然日切键，所以跨午夜会拆成两场，不要拿演示数据当真实行为。
- `npm run build` 不查 TS 类型（esbuild 剥类型），字段漏了要浏览器实测。
- 用 `?scene=off` 测空索引；不要为了测空态去改数据库。

**验证**：
```bash
cd /Users/seveno/WanFlow/src-tauri && cargo test   # ✓ 53 passed
cd /Users/seveno/WanFlow && npm run build          # ✓ exit 0，53 modules，css 69.08 kB / js 189.81 kB，658ms
```
- 1440×900（/tmp/wanflow-scene-1440b.png）：按场景 **15 场**（按天 11、按事件 12）；11/02、11/03 因 2.4h 停顿各多切一场；页头 `18:17 – 18:40`、时间线行内显示开始时间；状态「已建场景」。
- 空索引（/tmp/wanflow-scene-fallback.png，`/?scene=off`）：启动回退「按事件」、状态「未建索引」；点「按场景」toast「还没有场景索引…」且不切走。
- 重建：点「重建场景」→ toast「场景已重建：15 场 · 159 张」→「已建场景」→ 可切场景 15 行。
- 显影场景页：15→14 场、册子 +1；toast 撤销后 14→15、册子回到原状。
- 768（/tmp/wanflow-scene-768.png）：日签行「按天/按事件/按场景 + 重建」，`scrollHeight === innerHeight`，无纵向溢出。

**已知 / 风险**：
- 真实库仍是 emb 0/30、CLIP 模型未下载 → 0.82 / 90min / 6h 与三项验收指标都还没跑。
- 部分照片有场景键、部分没有时，空键按 6h 事件间隔兜底；真实建索引过程中会短暂出现混合状态。
- 精选册与成页方式解耦：册子记显影当时的页，切模式不丢；跨模式同样一批照片仍可能各记一次（既有小债）。
- 演示 mock 的 `withEmb` 报满额，避免出现「15 场 + 159 张没有向量」的自相矛盾提示；真实后端不受影响。

**回滚**：`git revert 2893e41`（纯前端 + 只读列；`scene_group` 列留在库里不影响旧代码）。
## 2026-11-05 · 真实库建索引 + 场景阈值校准（第 2/3 步）

**做到哪**：真实库跑通 CLIP 嵌入与场景重建；新增可重跑的校准工具；阈值暂维持默认值，等真实家庭照片定稿。

**第 2 步：真实库端到端（数据层）**
- 模型已下载到 `~/Library/Caches/com.wanflow.app/models`：`clip-vit-b32-q8.onnx` 153,695,702 B、`clip-vit-b32-tokenizer.json` 2,224,119 B（hf-mirror 源，脚本 `/tmp/dl-clip.sh`，下载 job 退出码 0）。
- 用临时集成测试（已删）直接调 `clip::Clip::load` + `scene::rebuild`，绕过需要 AppState 的 Tauri 命令：30 张 thumb（480×320）逐张嵌入 → 写 `media.emb / emb_model` → `rebuild`。
- 结果：`emb` 30/30、维度 512、范数 1.0000、单张 26–55 ms；`rebuild#1 changed=30`、`rebuild#2 changed=0`（幂等）；`scene_group` 30 个不同值。
- 真实库 30 张全是彼此无关的风景/动物/静物照（fjord、鹰、咖啡、狮子、草莓、海象、东京夜景…），**没有同场景多拍，也没有人脸**；所以「30 场 = 30 张」是正确的，不是聚类失效。
- `npm run tauri dev` 启动成功（PID 93491，窗口存在）；macOS `screencapture` 被录屏权限拦住，无法自动截图，UI 证据仍来自浏览器演示库。DB 三列为 30/30/30，UI 读同一列，路径已通。

**第 3 步：校准工具 + 现有数据能测到的结论**
- 新增 `src-tauri/tests/scene_calibration.rs`（`#[ignore]`，不进 CI）：读 `WF_CALIB_DIR` 下图片与可选 `labels.csv`（`file,scene[,ts]`），嵌入后按 `min_sim × max_gap` 网格输出「场景数 / 误并簇 / 拆分率 / 纯度」。
  ```bash
  WF_CALIB_DIR=/tmp/wf-calib-30 cargo test --test scene_calibration -- --ignored --nocapture
  ```
- 用真实库 30 张（每张独立场景，labels 自成一类）跑：0.76–0.86 全部 30 场、误并 0、纯度 100%；0.72 时出现 1 个误并簇（28 场、纯度 93.3%）。
- 代理变体实验（同一张真实照片做 60–70% 裁切/45–55% 裁切+2° 旋转/模糊，模拟另一台设备的构图；临时测试，已删）：
  - 同源相似度 n=90：min 0.632 / p10 0.804 / 中位 0.916 / max 0.981；
  - 异源相似度 n=435：p50 0.564 / p90 0.673 / p99 0.752 / **max 0.782**；
  - 4 张一场的合成时间线扫描：0.78 → 92.2%、0.80 → 90.0%、**0.82 → 85.6%**、0.84 → 77.8%，0.78–0.86 误并均为 0。
- **结论/取舍**：默认 `0.82 / 90min / 6h` 暂不改。0.82 是「代理数据上仍 ≥80% 合并率」的最高阈值（0.84 掉到 77.8%），且高于异源 max 0.782；降到 0.78 虽到 92%，但离异源上限太近，真实家庭照片（同人同景）误并风险更大。真正的定稿必须等真实同场景样本。

**没解决 / 需要用户**
- 三项验收里「跨设备同场景合并 ≥80%」无法用当前库测（无同场景多拍）；「异场景误并 ≤10%」「单日场景数与人工差 ≤20%」在 30 张上均为 0，但样本是库存照片，代表性有限。
- 下一步需要：一个含「同场景多拍 / 跨设备同一天」的真实家庭照片目录（3–5 天即可），或授权读 Photos 图库导出样本。

**验证**：
```bash
cd /Users/seveno/WanFlow/src-tauri && cargo test   # ✓ 53 passed；scene_calibration 1 ignored
cd /Users/seveno/WanFlow && npm run build          # ✓ exit 0，53 modules，css 69.08 kB / js 189.81 kB，665ms
sqlite3 ~/Library/Caches/com.wanflow.app/wanflow.db \
  "select count(*), count(emb), count(scene_group), count(distinct scene_group) from media;"  # 30|30|30|30
```

**回滚**：`git revert 21f4bb9`（只删校准工具）；数据库里的 `emb / scene_group` 是派生数据，可随时重建，不需要回滚。

**别踩**：
- `embed_all` 嵌的是 **thumb**（480×320），不是原图；thumb 为空的行会被跳过。
- 校准工具是集成测试，crate 名是 `wanflow_lib`；`smart`/`state` 是私有模块，别在 tests 里引用。
- `scene::rebuild` 读的是 `COALESCE(time_overrides, base_time)`，时间修正会改变场景成员；重建要在时间修正之后跑。
## 2026-11-05 · 发布 v0.1.0（首个公开版本）

**做到哪**：本地安装替换为本版构建；打 tag、推 GitHub、建 Release 并上传 dmg；CI 绿。

**构建**
- `npm run tauri build`（release，缓存命中，约 2 分钟）：`WanFlow.app` 52.07 MiB、`WanFlow_0.1.0_aarch64.dmg` 16.97 MiB（17,794,627 B）。
- `CFBundleShortVersionString = 0.1.0`、`CFBundleIdentifier = com.wanflow.app`、`lipo -archs = arm64`。
- 签名状态：`codesign -dv` 显示 `adhoc, linker-signed`，无 Developer ID → 首次打开需右键「打开」或系统设置放行；未公证。

**本地更新**
- 旧版 `/Applications/WanFlow.app`（2026-11-04，52M）备份到 `/tmp/WanFlow-old-20261105-200508.app`，用 `ditto` 覆盖为新构建。
- `open -a /Applications/WanFlow.app` 启动成功（PID 98513），`osascript ... quit` 干净退出。

**发布**
- 提交：b20a3f5 `chore: 发布 v0.1.0`（只含 CHANGELOG.md，+42；三处版本号本来都是 0.1.0，无需 bump）。
- 标签：v0.1.0 → f88982c（annotated），已推送到 origin。
- Release：https://github.com/sevenaaaaaaaaa/wanflow/releases/tag/v0.1.0 ，资产 `WanFlow_0.1.0_aarch64.dmg`（state=uploaded）。
- dmg SHA256：`155882e56537d339c903310c2da83283bde92198695b7d7e64987569fe253c3b`。
- CI：run 42024411353，16s，success。
- 回滚口径：**不要删已发布的 tag**；有问题发 v0.1.1 修。本地退回旧版用上面备份 app（`ditto` 回去）。

**发布文档**
- 新增 `CHANGELOG.md`：按用户可感知的变化写导入/整理/挑图/智能/交付/隐私 + 已知限制。
- 本文件所指 `docs/发布与更新.md` 的三处版本号规则本轮已验证；首次发版无需 bump。

## 2026-11-06 · 前端去装饰（按宿主微件视觉规范）

**起因**：用户贴了一份「宿主内嵌微件」的视觉规范（扁平、无渐变/投影/模糊、字重只用 400/500、最小字号 11px、边框 0.5px、无 emoji），要求直接改造 WanFlow 界面。点选前已说明这是设计系统级改动。

**做在哪个范围**（8 文件，+163/−274，提交 52ac1c5）
- `src/tokens.css`：删 `--shadow / --shadow-sm / --shadow-lift / --blur-1 / --blur-2 / --paper-grain`；`--glass / --glass-strong / --glass-border` 改为不透明表面色 + `--border-1`（深色下分别是 `--surface-1` / `--surface-2`，浅色下都是白）。
- `src/styles.css`：顶栏、Dock、命令面板、灯箱、Toast、重复面板去 `backdrop-filter` 与投影；`.app-shell` 去强调色辉光；扫描条与 `analyze` 去渐变；网格悬停去抬升投影（保留选中 2px 环）；遮罩透明度 .48/.55 → .72 补偿失去的模糊。
- `src/components/Storyline.vue`：`.story` 去两层 radial 辉光与整页颗粒层；`.spread` 去相纸颗粒与五层投影（只留 `0 0 0 .5px var(--paper-edge)`）；删 `.spread-wrap::before` 暖光与 `.spread.developing::after` 白闪；`.develop` 按钮去渐变/发光；胶片条与精选册去掉悬停投影；时间轴圆点与进度条去 glow。
- `src/components/EmptyState.vue`：`.paper` / `.stamp` 投影改 0.5px 环；`.shot` 去 `backdrop-filter`；主按钮上的 `kbd` 改浅底（原来绿底黑字发糊）。
- `src/components/{PhotoGrid,DupPanel}.vue`：两处 emoji 兜底（🎬 / 🖼️）换成空占位 / 文字「无缩略图」。
- 全局：`font-weight: 550|600|650|700` → 500；`font-size < 11px`（41 处）→ 11px；`border: 1px` → `0.5px`（39 处）。

**验证**
- `npm run build` 通过（53 modules，CSS 64.25 kB / gzip 11.93 kB）。
- 无头 Chrome（playwright 缓存的 Chrome for Testing）+ `npm run dev` 截图核对四屏：故事线主界面 / `?empty` 空状态 / 网格 / 820 窄屏；图存 `docs/shots/flat-*.jpg`（`flat-storyline-1440`、`flat-empty-1440`、`flat-grid-1440`、`flat-storyline-820`）。
- 残留检查：`--shadow*` / `--blur-*` / `--paper-grain` 引用为 0；`backdrop-filter` / `text-shadow` 只剩 0；`font-weight` 只剩 400/500。

**故意没改的（规范与本产品冲突，需要时再说）**
- 图表/图形里的「渐变」其实是画 1px 线的手法：相纸四角印刷角标、刻度尺、胶片栏分隔线、禁用斜杠 —— 删了图就没了，保留。
- `EmptyState` 里 `.p0–.p3` 的渐变是**占位照片**（样例影像），属内容不属装饰，保留。
- `position: fixed`：灯箱 / 命令面板 / 抽屉 / 引导层在用。规范禁 fixed 是因为 iframe 视口靠内容撑高；Tauri 里没有这个限制，保留。
- 图标：规范要求用 Tabler 线性图标库；本仓库 `src/components/Icon.vue` 是自绘 16 网格线性图标，换库要加依赖并改 21 个文件，本轮未动。
- 字号/标题：规范要求 h1 22 / h2 18 / h3 16；WanFlow 是杂志式展示字号（`--fs-5..7`，日号最大 76px），改成 22px 会把「一天一页」的版式压垮，保留现有阶梯。
- 明暗双主题：规范要求强制深色；本产品双主题已发版，保留。

**回滚**：`git revert 52ac1c5`（纯样式与两处模板占位，无数据/接口变更，不需要重建索引）。

**别踩**
- `--glass-strong` 现在是**不透明**的：任何依赖它做半透明背景的新组件都会变成实心块。
- 最小字号抬到 11px 后，窄屏（<760px）胶片条与时间轴更挤；真实数据下要复看 `f-no` / `f-badge` / `gt-state` 会不会撞。
- 相纸投影去掉后，深色背景下白纸与照片的分界只靠 0.5px `--paper-edge`；若真机上觉得「飘」，优先加一圈 `--border-1` 而不是恢复投影。

## 2026-11-06 · 接入 ui-ux-pro-max 设计系统（Organic Biophilic · calm teal）

**起因**：用户指定用 `/skills/ui-ux-pro-max` 这个设计。上一轮的「去装饰」只解决干净问题，没有色彩与字体方向。

**怎么定的**
- 跑 `search.py "photo library organizer family memories warm editorial calm" --design-system --persist -p WanFlow --output-dir <repo>`，产出 style = Organic Biophilic、色板 = sage neutral + calm teal（#6B7280 / #0891B2 / #F5F5F0）、字体 = Lora + Raleway。
- 自动分类把项目误判成 wellness/yoga，且版式给的是 landing page 结构。**色板与气质采纳，版式与「有机曲线」不采纳**，并按桌面工具收敛：圆角 10/12/16/20、动效保持现有五档。
- 交叉查了 `--domain color "photography neutral warm"`（结果偏纯黑白暗房）与 `--domain typography`（结果偏全衬线）；最终保留「衬线标题 + 无衬线正文 + 等宽元数据」三层，避免把工具做成杂志阅读器。
- 落盘 `design-system/wanflow/MASTER.md`（含 WanFlow Adaptations：类别修正、token 映射、对比度实测、未落地项）。

**改了什么**（`src/tokens.css` 全量重写 + 三处组件微调）
- 深色：`--bg-0 #0c0e0e` / `--surface-1 #161a19` / 文字 `#f1f4f1…#8b948d`；强调 `#22b8d3`，`--on-accent #04212a`。
- 浅色：暖纸底 `#f5f5f0`、纯白卡面、墨 `#0f172a`；强调 `#0891b2`，`--accent-ink #0e7490`。
- 圆角档位 4/10/12/16/20/pill；新增间距阶梯 `--sp-1..8`；新增两级投影 `--shadow-1/2`。
- 投影只给浮层：`.modal` / `.palette` / `.undo-toast` / `.dup-panel` / `.lb-nav` / `.dock` / `.spread`（相纸）/ `.tour-card`。列表与卡片继续 0.5px 发丝。
- 旧绿底硬编码清掉：`.cellbtn`、`.cell .state`、`.cell .tag`、`.cell .score`、三处遮罩、引导卡按钮、`EmptyState` 的 var 兜底，全部改中性或青。
- 字体栈补 `Raleway` / `Lora` 打头：本机没装就落到原有系统字体，**不联网取字体**（本地优先产品）。

**验证**
- `npm run build` 通过（CSS 63.76 kB / gzip 12.16 kB）。
- 对比度实测（AA 普通文字 ≥4.5）：深色 `--text-4` 6.19、`--text-2` 11.06、`on-accent/accent` 7.06；浅色 `--text-4` 4.60、`--text-3` 7.58、`accent-ink/white` 5.36、`on-accent/accent` 4.54。
- 截图四张存 `docs/shots/design-*.jpg`：深色故事线、深色网格、浅色故事线、浅色空状态（浅色是临时改 `theme` 初值 + 关掉引导拍的，文件已还原）。

**回滚**：本提交是纯 token + 配色替换；`git revert <sha>` 即回到 52ac1c5 的扁平灰绿版。

**别踩**
- 强调色换青后，再写 `oklch(from var(--accent) …)` 仍然有效，但**不要再写死 150°/145° 的绿 hue**，深色下会显脏。
- `--on-accent` 是深青黑（不是白）：青底上放白字只有 3.8:1，不达标。
- 浅色 `--border-1` 特意压到 `#dcdcd2`（设计系统给的是 `#EDEEEF`，在 `#f5f5f0` 上几乎看不见）。
- 浅色下胶片条缩略图 `opacity: .58` 会比深色更淡；真实照片若觉得糊，调 `.frame` 的 opacity 而不是加投影。

## 2026-11-07 · 发版 v0.2.0（浅色默认 + 新视觉）

**做到哪**：浅色设为默认 → 升 0.2.0 → 构建 → 打 tag 推送 → GitHub Release 上传 dmg → 本机 `/Applications/WanFlow.app` 替换并启动验证。

**代码改动**
- `index.html` 首帧定主题的内联脚本：读 `wanflow-theme`，没记录就写 `light`，避免启动时先闪深色。
- `src/App.vue`：`theme` 初值 `dark → light`。
- 版本三处同步 0.2.0：`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`；构建后 `Cargo.lock` 里 wanflow 版本随之更新（另有 chore 提交）。
- `CHANGELOG.md` 新增 v0.2.0 段（视觉、默认浅色、两处修复、已知限制照抄）。

**构建**
- `npm run tauri build`：Rust release 23.81s（缓存命中），bundle 阶段约 40s。
- `WanFlow.app` 52.07 MiB；`WanFlow_0.2.0_aarch64.dmg` 16.97 MiB（17,794,774 B）。
- `CFBundleShortVersionString = 0.2.0`、`CFBundleIdentifier = com.wanflow.app`、`lipo -archs = arm64`。
- 签名：`adhoc, linker-signed`，无 Developer ID → 首次打开仍需右键「打开」；未公证。
- dmg SHA256：`91320c7ddeede34367f746bcc811ae21cfbdc0afb2becabeeb44fbd4e207d218`。

**发布**
- 提交：`80a7bc6` feat（浅色默认 + 0.2.0）、`03d1788` chore（Cargo.lock）；已推送 main（`471ea01..03d1788`）。
- 标签：v0.2.0（annotated）→ `03d1788`，已推送到 origin。
- Release：https://github.com/sevenaaaaaaaaa/wanflow/releases/tag/v0.2.0 ，资产 `WanFlow_0.2.0_aarch64.dmg`（state=uploaded）。

**本机更新**
- 旧版 `/Applications/WanFlow.app`（0.1.0）移动到 `/tmp/WanFlow-old-20261107-000758.app`（用 mv 不用 rm，回退直接 mv 回去）。
- `ditto` 覆盖安装；`open -a` 启动，PID 76041，14s 后仍在（RSS ~109 MB），未崩溃。
- 回退：`osascript -e 'tell application "WanFlow" to quit'` → `mv /Applications/WanFlow.app /tmp/WanFlow-0.2.0-bad.app` → `mv /tmp/WanFlow-old-20261107-000758.app /Applications/WanFlow.app`。

**别踩**
- 发版前必须确认 `dist/` 已含 `index.html` 的内联主题脚本（`grep wanflow-theme dist/index.html`），否则装出来的包还是会闪深色。
- `defaults read <app>/Contents/Info.plist CFBundleShortVersionString` 是判断装成功没的唯一口径，别凭 App 名字猜。
- tag 不要删；有问题发 v0.2.1。

## 2026-11-07 · 补发 v0.2.1（版本号跟随安装包）

**为什么补发**：0.2.0 装好后发现欢迎页右上角仍显示 `v0.1` —— 那串是一年前写死的字面量，不跟版本号走。tag 不删，改发 0.2.1。

**改了什么**
- `vite.config.ts` 增加 `define: { __APP_VERSION__: JSON.stringify(pkg.version) }`（读 package.json）。
- 新增 `src/env.d.ts` 声明 `__APP_VERSION__`。
- `EmptyState.vue` 版本号改渲染 `v{{ version }}`，`const version = __APP_VERSION__`。
- 版本三处同步 0.2.1；CHANGELOG 补 v0.2.1 一条。

**验证**
- `npm run build` 通过；dev 页面截图确认显示 `v0.2.1`（`docs/shots/` 未另存，见 /tmp/wf-ver.png）。
- `npm run tauri build`：app 52.07 MiB、dmg 16.97 MiB（17,794,673 B）；`CFBundleShortVersionString = 0.2.1`。
- dmg SHA256：`c86095f88fe8e6185dabacd3b460829572d22a521178fdb1eaa4514974e107da`。

**发布**
- 提交 `c7997b7`（fix + 0.2.1）、`1ee03e7`（Cargo.lock）；已推 main（`38194f0..1ee03e7`）。
- 标签 v0.2.1 → `1ee03e7`，已推送。
- Release：https://github.com/sevenaaaaaaaaa/wanflow/releases/tag/v0.2.1 ，资产 `WanFlow_0.2.1_aarch64.dmg`（uploaded）。

**本机更新**
- 0.2.0 移动到 `/tmp/WanFlow-0.2.0-20261107-001123.app`；`ditto` 装 0.2.1；`open -a` 启动 PID 77749，15s 后仍在（RSS ~111 MB）。
- 回退：quit → `mv /Applications/WanFlow.app /tmp/WanFlow-0.2.1-bad.app` → `mv /tmp/WanFlow-0.2.0-20261107-001123.app /Applications/WanFlow.app`。

**别踩**
- 以后再改版本号：**只改 package.json + tauri.conf.json + Cargo.toml 三处**，界面会自己跟上（0.2.0 前不是这样）。
- `src/env.d.ts` 不能删，删了 `__APP_VERSION__` 会变成未声明全局。

---

## 2026-11-07 22:20 · DSH / lead · 开发机（macOS）

**做到哪**：按用户要求同步远端。`git fetch --prune` 拿到标签 v0.1.0 / v0.2.0 / v0.2.1，`main` 从 ac6b71c 快进到 34e9a95（44 个提交，+7319/−618）。同步前工作区有 21 处未提交改动（12 个已跟踪修改 + 9 个未跟踪文件/目录：faces.rs / family.rs / chat.rs / FamilyPanel.vue / agent_e2e.rs / face_e2e.rs / family_bench.rs / assets/ / docs/DESIGN.md，10-25~10-29 期间其他 agent 遗留），已整体 `git stash push -u` 存为 stash@{0}，一个字节未丢。

**为什么停**：同步完成。这批 WIP（family/faces/chat 功能线，基线是旧的 ac6b71c）是否恢复到 v0.2.1 新基线上，等用户决定。

**下一个动作**：`npm install`（package-lock 随 0.2.0/0.2.1 有锁定提交，node_modules 可能落后），然后 `npm run tauri dev` 验证 0.2.1。

**别踩**：
- faces.rs / family.rs / chat.rs 等**没有丢**，在 stash@{0}；恢复用 `git stash pop`（先 `git stash show -p stash@{0}` 过目）。
- 恢复时 9 个文件（App.vue、api.ts、SmartPanel.vue、lib.rs、db.rs、clip.rs、smart.rs、commands.rs、embed_bench.rs）远端同样改过，大概率要解决冲突，pop 后别直接当能编译。
- stash 里的 `assets/tokens.css`、`docs/DESIGN.md` 是旧设计草案；现行口径是 `design-system/wanflow/MASTER.md` + `src/tokens.css`，恢复时别两套混用。

**验证方式**：`git log --oneline -1` 应为 34e9a95；`git status --short` 只应有 STATE.md / HANDOFF.md；`git stash list` 应有 1 条。

**未提交的改动**：STATE.md、HANDOFF.md（本条收工记录，如需入库走 `docs:` 提交）。

---

## 2026-11-07 23:35 · DSH / lead · 开发机（macOS）

**做到哪**：两项功能完成，全部落在分支 `crew/family-ai-update-check`（未推送）：

1. **家人/人脸/AI 功能线恢复合并**：stash 先固化为永久快照 3346fd4（旧基线 ac6b71c），再合并进 v0.2.1（a743b26）。新增 faces.rs（386 行）/ family.rs（435）/ chat.rs（302）/ FamilyPanel.vue（189），lib.rs 注册 7 个命令（family_* ×6 + agent_select），App.vue 接入家人面板与 clip://done|error 事件回传，api.ts 补 4 个类型 + 7 个方法。冲突仅 3 个文件（lib.rs / App.vue / api.ts），按「新版结构优先、旧功能全部移植」解决；另加 users 图标（2a398ef）。
2. **应用内检查更新**（e1de2cb）：`api.checkUpdate` 匿名调 GitHub Releases API 与 `__APP_VERSION__` 比对；入口两处：⌘K「帮助 → 检查更新…」、欢迎页版本行「检查更新」；发现新版时复制 dmg 地址到剪贴板并 toast，限流/断网时 toast 说明原因。

**为什么停**：功能完成待用户验收；未推送、未合并 main、未重新打包。

**下一个动作**：验收通过后 `git push -u origin crew/family-ai-update-check` → 合并 main → `npm run tauri build` 出新安装包并替换 /Applications/WanFlow.app；验收前可先 `npm run tauri dev` 真机点一遍。

**别踩**：
- 旧库 faces 表已有 2405 行聚类数据（10 月开发版跑的），persons 为空：FamilyPanel 首开会显示未命名聚类，注册名字后才能按人筛选；agent_select 走 Ollama，未装时按钮会提示「未安装」。
- 合并把旧设计文档带回来了：`docs/DESIGN.md` + `assets/tokens.css` 是旧体系存档，口径已在 AGENTS.md 改为 `design-system/wanflow/MASTER.md` + `src/tokens.css`。
- 存量组件有硬编码色（Arena / DupPanel / SmartPanel / EmptyState），属 v0.2.1 遗留，新代码不得新增，待专项清理。

**验证方式**：`cargo test`（54 绿 / 0 失败）+ `npm run build`（611ms）+ 浏览器冒烟截图 `docs/shots/smoke-update-check.png`（⌘K 检查更新 → toast「已是最新版本 v0.2.1」）。

**未提交的改动**：无（本段与截图一并提交）。

---

## 2026-11-09 12:05 · DSH / lead · 开发机（macOS）

**做到哪**：按两轮设计审计（unslop + landing-page-design）合并结论的 Top1-3 完成整改，提交 903a4fd：
1) 面板 emoji 全部换成线框图标（13 处：SmartPanel 6 / SuggestionsPanel 4 / Arena 2 / FamilyPanel 1），Icon.vue 新增 album / bulb / camera / blur / trophy / exposure 六个图标，规格沿用 16×16、stroke 1.6、currentColor；
2) 非 token 颜色归位：\`#fca5a5\` → \`--danger-ink\`（6 个文件）、\`#fff\` on accent → \`--on-accent\`、EmptyState 回退 hex 删除、Arena 从旧主题（--bg2/--bg3/--line/--muted）整体迁移到现行 token（surface/border/text/hover），并把 2px 边框、40px 横向滑入、0.18s ease 收敛；
3) 动效收敛：删除 ease-spring / ease-bounce / ease-in / ease-in-out 曲线（保留唯一 --ease-out），18 处弹簧过渡改基础曲线，悬停位移 -5px 收到 -2px，胶片格入场从 scale(.94)+translateY(10px) 改 translateY(4px) 淡入，\`--dur-2\` 18→20ms 对齐 200ms 下限。

**为什么停**：Top1-3 完成待验收；Top4（间距/字号尺度化）与 Top5（演示样片假照片）未做。

**下一个动作**：真机 \`npm run tauri dev\` 看三个面板（精选 / 家人 / 连拍对比）图标与颜色；验收后推送分支 → 合并 main → 打包。

**别踩**：Arena.vue 之前整套用的是旧主题变量（--bg2 等），换主题只换了一半会翻车——本次已整体迁移，若后续又见 var(--bg2)/var(--line) 即回退。

**验证方式**：\`npm run build\` 通过（1.09s）；残留扫描 0 处（ease-spring/ease-bounce/fca5a5/旧变量）；浏览器冒烟：智能面板与家人面板图标正常（截图 /tmp/unslop-audit/03-smartpanel.png、04-family.png）。

**未提交的改动**：无（STATE/HANDOFF 随后随本条提交）。

---

## 2026-11-09 09:50 · DSH / lead · 开发机（macOS）

**做到哪**：v0.2.2 收尾 + 打包 + 本地替换，提交 1a7a1d4。
1) 上一轮漏网的两处 `⏳`（FamilyPanel:120、SmartPanel:188）改成 `<Icon name="time" :size="12" />`，动效保持静态（上一轮刚收敛，没加转圈）；
2) `package.json` / `package-lock.json` / `src-tauri/tauri.conf.json` / `src-tauri/Cargo.toml` 四处置 0.2.2；
3) release 构建出 `WanFlow.app`（48M，Info.plist 0.2.2）与 `WanFlow_0.2.2_aarch64.dmg`（18,845,063 B ≈ 18.0 MiB，`hdiutil verify` VALID，sha256 `f27d34bb603ac358c2546c050cd97957764fa417bd516bed319e43069abdb578`）；
4) `/Applications/WanFlow.app` 先备份到 `/tmp/WanFlow-backup-0.2.1.app` 再替换，启动确认 0.2.2 在跑。

**为什么停**：push 分支、合并 main、发 GitHub Release 三件事都要用户逐条点头（项目规矩），本轮只做到本机可运行。

**下一个动作**：`git push -u origin crew/family-ai-update-check` → 合并 main → `git tag v0.2.2 && git push origin v0.2.2` → 用上面那个 dmg 发 Release。

**别踩**：
- `npm run tauri build` 的 dmg 步骤会挂死（bundle_dmg.sh 走 osascript 让 Finder 排版，无 GUI 权限时永久卡住，本次卡 70s+ 日志零增长）。kill 掉卡住的 osascript 后 `.app` 已在 `bundle/macos/`，用 `hdiutil create -volname WanFlow -srcfolder <WanFlow.app> -ov -format UDZO <out>.dmg` 兜底出包即可。
- 上一轮的证据截图在 `/tmp/unslop-audit/`（01-default / 02-toolbar / 03-smartpanel / 04-family），属临时目录，要留档得自己搬进 `docs/shots/`。
- 本机 System Events 读窗口数不可靠（本次 Finder 也返回 0），核窗口用 CoreGraphics：`CGWindowListCopyWindowInfo` 能看到 WanFlow 两个窗口（主窗 1360×860 onscreen）。

**验证方式**：`npm run build` 1.50s / 56 modules；`grep -rn '⏳' src/` → 0；`hdiutil verify` → checksum VALID；`defaults read /Applications/WanFlow.app/Contents/Info.plist CFBundleShortVersionString` → 0.2.2。

---

## 2026-11-09 11:05 · DSH / lead · 开发机（macOS）

**做到哪**：Top4 选 A 案（只具名、不改观感），提交 ab1e56b。
1) `tokens.css`：间距阶梯从「`--sp-1..8` = 4/8/12/16/24/32/48/64」改成**按像素值命名**「`--sp-<px>`」，并补全代码里实际在用的 29 个值（1/1.5/2/2.5/3/4/5/6/7/8/9/10/11/12/13/14/15/16/18/20/22/24/26/28/30/34/40/56/84）。旧 8 档此前**使用次数为 0**，改名无风险。
2) 292 处间距声明（padding/margin/gap 及长写）里的裸 px 改成 `var(--sp-<px>)`，涉及 13 个文件（Storyline 105 处、styles.css 68 处最多）；负值走 `calc(-1 * var(--sp-N))`；`1.5px/2.5px` 用 `--sp-1_5`/`--sp-2_5`。
3) 4 处 `12.5px/13.5px` 字号回 `--fs-2/--fs-3`（与 token 值完全相同，零观感）。

**为什么停**：A 案到此为止。真正的 4pt 网格收敛（10/14/18/9/7 → 8/12/16）会改观感，属 B 案，要逐页截图核对，单独排。

**下一个动作**：真机看一眼确认没崩；然后决定要不要推 main。

**别踩**：
- **验证靠「解析后逐字符比对」**，不是靠目测：先 `cp dist/assets/*.css /tmp/before.css`，改完再 build 出 `/tmp/after.css`，把 `var(--sp-N)` 还原成 `Npx`、`calc(-1 * var(--sp-N))` 还原成 `-Npx`，再把 padding/margin 简写展开成 4 值、把 `data-v-<hash>` 与 keyframes 后缀 hash 抹平，两侧应完全相同（本次 IDENTICAL）。脚本 /tmp/refactor-spacing.mjs、/tmp/verify-css.mjs 可复用。
- `.ai-progress { color: #a78bfa }` 是仍未处理的硬编码紫（v0.2.1 留存），本次只改了同一行的 margin，未动颜色。

**验证方式**：二次跑改写脚本 → 0 处（幂等）；`grep -ro 'var(--sp-' src/ | wc -l` → 402；裸 px 间距残留 0；`npm run build` 693ms 通过；解析比对 IDENTICAL。

---

## 2026-11-09 11:00 · DSH / lead · 开发机（macOS）

**做到哪**：把间距 token 化按 0.2.3 发出去。
1) 版本四处置 0.2.3（1b23882 + Cargo.lock 56cd4ac）；
2) `npm run tauri build -- --bundles app` —— **绕过 dmg 步骤**（已知会卡），只出 `.app`（48.09 MiB），再用 `hdiutil create -volname WanFlow -srcfolder <WanFlow.app> -ov -format UDZO <out>.dmg` 出 dmg（18,844,512 B，sha256 `def3a566e84efa4555078a9514cc82e1914b57c38e1ff692b0e71353570ab01e`）；
3) `/Applications/WanFlow.app` 备份 0.2.2 → 替换为 0.2.3（`/tmp/WanFlow-backup-0.2.2.app`），启动后 CoreGraphics 确认主窗 1360×860 onscreen；
4) 推 main → tag v0.2.3 → `gh release create` 附 dmg（Latest，asset uploaded），main 上 CI success。

**为什么停**：本轮工作全部发出，无剩余步骤。

**下一个动作**：下一轮做 B 案（间距向 4pt 网格收敛，按页面推进）+ Top5（空状态演示样片换真照片）。

**别踩**：
- `tauri build` 加 `--bundles app` 就不会进 bundle_dmg.sh，dmg 自己用 hdiutil 出，稳。
- 发版后 `Cargo.lock` 会被 build 改一行版本号，记得单独提交（`chore: Cargo.lock 版本字段跟随 x.y.z`）。

**验证方式**：app = 48.09 MiB / Info.plist 0.2.3；dmg 校验 sha256 与 Release 资产一致（18,844,512 B）；`gh release view v0.2.3` → Latest、asset uploaded；CI success。

**未提交的改动**：无。

**未提交的改动**：无。

**未提交的改动**：无。

## 2026-11-09 ·  v0.3 批量处理第一项：选中照片加入已有精选集

**背景**：v0.2.x 的精选集只能由「智能精选」创建（`create_album` 一次成型），人工挑选后没法把一批照片补进已有相册。蓝图 v0.3 的「属性批量 → 相册归属」就缺这一块。

**改了什么**
- `src-tauri/src/smart.rs`：新增 `add_to_album_conn` / `remove_from_album_conn` 纯函数 + 两个 `#[tauri::command]` 包装。加入用 `INSERT OR IGNORE`，所以重复加入不报错、只返回真正新增的行数；移除只动指定相册。
- `src-tauri/src/lib.rs`：注册 `add_to_album` / `remove_from_album`（命令数 41 → 43）。
- `src/api.ts`：`addToAlbum` / `removeFromAlbum`。
- `src/components/AlbumModal.vue`（新）：列出现有精选集（名称 + 张数）单选，或输入名字「新建并收下」；全部用 token，无硬编码色；空选中时按钮禁用。
- `src/App.vue`：命令面板「整理 → 加入精选集…」、网格 Dock「入册」按钮、`Esc` 关闭（并入 `closeTop` / `anyOverlay`）。
- `src/dev/mock.ts`：演示库预置「周岁」「每周一张」两本，浏览器里能直接试。

**验证**
- `cargo test`：**57 passed**（原 54 + 新增 3：幂等计数、缺集 / 空选中报错、跨相册互不影响）。
- `npm run build` 通过（CSS 70.47 kB / gzip 12.81 kB，JS 204.35 kB / gzip 73.71 kB）。
- 截图核对：弹窗（`docs/shots/album-join-1440.jpg`）与 1100 宽网格 Dock（含「入册」，无溢出）。
- 仓库硬编码色自检：`✓ 本次改动无硬编码颜色`。

**回滚**：`git revert b9b9653`（新增命令与组件，不动表结构；已写入的 album_members 行会保留，可手动删）。

**别踩**
- `add_to_album` 不改已有成员的 `score`（`INSERT OR IGNORE`）；要改分数得用 create_album 或另写命令。
- 浏览器里试功能走 `dev/mock.ts` 的假实现，真实路径只认 Tauri 命令；别把 mock 行为当后端语义。
- 选中为空时 Dock 不渲染动作栏，命令面板的「加入精选集…」会提示「先选照片」。

## 2026-11-09 · 标签 v1（v0.3 属性批量）

**背景**：蓝图 v0.3 的「超强批量处理」里，星级 / 时间 / 入册 / 导出都已就位（入册是同日另一条线的 b9b9653），缺的是**标签**——跨相册、跨时间轴的横向分组。按用户指示走 0.3 蓝图，不动顶栏那套 UI。

**设计（事件溯源，沿用决策那套）**
- `tags(id, name UNIQUE, created_at)`；`tag_ops(action_id, tag_id, media_id, added)` 记事件。
- `tag_members` 视图：每个 (tag, media) 只看未撤销事件里的最后一条 → add→remove→undo 语义自然正确。
- 撤销复用现有 `actions.undone`：⌘Z 走 `undo_last`，一次打标 = 一个动作组，整体回滚，原始 `tag_ops` 行永不删除。
- 幂等：只对真正变化的照片落事件；全都已带 / 全都没有时直接返回一句话，不写空动作（单测覆盖）。

**接口**
- `tag_list` → `[{id,name,count}]`（按数量倒序）
- `tag_assign(ids, name, remove?)` → 一句话 label；标签不存在时自动建（取消标签则报错，不凭空建）
- `list_media` 的 `ListQuery` 加 `tag_id`，筛选走 `EXISTS (SELECT 1 FROM tag_members …)`

**UI**
- 新增 `TagModal.vue`（照 AlbumModal 的设计 token 写法）：输入新建/复用 + 已有标签列表（点击打上、右侧移除）+ ⌘Z 提示。
- 网格 Dock 选区动作栏加「标签」；⌘K 加「打标签…」，并按当前标签动态生成「只看标签 X」/「清除标签筛选」。
- Dock 统计区在有筛选时显示标签 chip，点掉即清。
- `Icon.vue` 补 `tag` 线框图标（16 网格 / stroke 1.6）；`dev/mock.ts` 补两枚演示标签与筛选，浏览器里可直接试。

**验证**
- `cargo test`：62 passed / 0 failed / 1 ignored（新增 5 个标签单测：建标签、幂等不写事件、undo 重算、remove 后 undo 复原、空参/超长/不存在报错）。
- `npm run build`：62 modules，CSS 72.71 kB / gzip 13.01 kB，JS 207.93 kB / gzip 74.73 kB。
- 浏览器（demo mock）截图 `docs/shots/tag-modal-1440.jpg`：3 张选中 → 打标签面板、Dock「标签」按钮、两个预置标签可见。

**没做（v1.1 候选）**
- 缩略图上的标签 chip（要改 MediaItem 载荷 + PhotoGrid）；
- 常驻的标签筛选入口（现在在 ⌘K 里）；
- 标签改名 / 删除 / 合并；
- 按标签 + 决策的组合筛选（`ListQuery` 已经能叠，UI 没暴露）。

**回滚**：`git revert <sha>`。`tags` / `tag_ops` / `tag_members` 都是新增，回退代码后旧库照常打开；已打的标签留在库里，不碰原图。

## 2026-11-09 · .wanpack 整库打包（引擎一期）

**做到哪**：纯 Rust 引擎 + 4 个 Tauri 命令，不碰 UI。默认只打元数据（不复制媒体字节），目标场景是「换台机器继续整理」。

**文件**
- 新增 `src-tauri/src/wanpack.rs`（~700 行含测试）：manifest 读写、store-only ZIP 读写、VACUUM INTO 快照、sha256、路径重映射、原子落盘。
- `src-tauri/src/lib.rs`：`pub mod wanpack;` + 注册 `wanpack_plan / wanpack_pack / wanpack_inspect / wanpack_restore`。
- `src-tauri/src/commands.rs`：4 个薄封装（库路径取 `cache_dir/wanflow.db`，版本取 `app.package_info()`）。

**几个关键决定**
- **不引入 zip crate**：`cargo metadata --offline` 显示它会连带降级 21 个传递依赖（jiff / wasm-bindgen 一族）。改成自写 store-only ZIP（写读各一百多行），依赖零变动；产物仍可被系统 `unzip` 打开。
- **快照用 `VACUUM INTO`**：产出一致性快照，且自动含 WAL 里已提交内容；快照路径的 `'` 要手动双写转义（VACUUM INTO 不能绑参）。
- **老库兼容**：真实库是 0.2.1 时代的，没有 `tags` / `faces` 表，`COUNT(*)` 会报 `no such table`。`count()` 现在把这类错误按 0 处理，恢复时再由 `db::init` 补建表。
- **路径边界**：`/a/b` 不能吃掉 `/a/bc`；macOS 的 `/var` ↔ `/private/var` 用「先 canonicalize 父目录再拼文件名」解决（目标文件还不存在，不能直接 canonicalize）。
- **不覆盖在用库**：命令层拦住 `dest == cache_dir/wanflow.db`，提示先恢复副本再替换（AppState 持有打开的连接，直接换文件会出事）。

**验证**
- `cargo test`：68 passed / 2 ignored（一个场景校准、一个手工 dump）。wanpack 6 个单测覆盖：打包→检查、恢复+重映射+标签/精选集随库、目录边界、目的在源内拒绝、目标已存在拒绝、dry-run 不落盘。
- 真实库冒烟：`WF_LIVE_DB=~/Library/Caches/com.wanflow.app/wanflow.db cargo test live_library_smoke -- --ignored --nocapture` → pack 30 张 / 9 条 actions / 221,925 B；restore 30 条路径重写、1 个来源重写、0 未映射，恢复后 media=30。
- 互通：`unzip -l /tmp/wf-live.wanpack` 列出 manifest.json + library.sqlite，`unzip -t` 报 No errors；`file` 认成 Zip archive（store）。

**回滚**：`git revert <sha>`（纯新增模块 + 注册线，无表结构变更、无数据迁移）。

**别踩**
- 打包是只读的，但 `VACUUM INTO` 会在**目的目录**写一个 `.wanpack.snapshot` 临时文件，成功/失败都要记得清理（当前实现成功时删）。
- ZIP 读实现只支持 method=0；将来若用别的工具产出压缩包，`zip_read` 会明确报「压缩条目」而不是静默失败。
- 恢复不校验目的盘剩余空间；大库（含人脸 embedding）预留 2 倍空间。

## 2026-11-10 · .wanpack 界面入口（打包 / 恢复）

**做到哪**：引擎之后接上入口——⌘K 两条命令 + 欢迎页一条链接，打包与恢复各有一次 dry-run 预览。仍然只搬元数据，不复制照片。

**改动**
- 新增 `src/components/WanpackModal.vue`：`mode=pack|restore`。打包：选位置 → 预览条数/体积 → 执行 → 显示路径、体积、sha256 前 12 位。恢复：选包 → 展示 manifest（版本/时间/内容）→ 选目标库 → 逐个来源挑新目录（不选就保留原路径）→ 执行 → 显示重写/未映射条数。
- `src/api.ts`：`wanpackPlan / wanpackPack / wanpackInspect / wanpackRestore` 四个封装 + 7 个类型。
- `src/App.vue`：`showWanpack` 状态、两条命令（导入与分析组）、浮层互斥、欢迎页事件接线。
- `src/components/EmptyState.vue`：按钮下方加「已经用 WanFlow 整理过？从整库包恢复…」链接。
- `src-tauri/src/wanpack.rs`：边界结构体加 `#[serde(rename_all = "camelCase")]`（前端 api.ts 是 camelCase），并加测试锁住 JSON 形状。

**验证**
- `npm run build` 通过（CSS 74.67 kB / gzip 13.28 kB，JS 215.19 kB / gzip 77.11 kB）。
- `cargo test wanpack`：7 passed / 2 ignored，新增 `boundary_json_is_camel_case`（断言 `dbBytes` / `wanpackVersion` 存在且 `db_bytes` 不存在）。
- 截图核对：打包模态、恢复模态、空状态链接（`/tmp/wf-pack2.png`、`/tmp/wf-restore2.png`、`/tmp/wf-empty-restore.png`）。
- 设计自检：新增组件零 hex/rgb；EmptyState 里剩下的 hex 是 DEMO 占位照片（内容，非新增）。

**没做 / 已知**
- 恢复只写新库文件，不替换正在用的库（引擎与命令层都拦着）；替换流程要等「退出→备份→换文件→重启」的专门设计。
- 模态里的目录选择用系统对话框，测试环境无法脚本化，只做了「选之前」的静态核对；真机点一遍才算验收。

**回滚**：`git revert <sha>`（纯新增组件 + 接线；无库结构变更）。

## 2026-11-10 · 替换在用库（wanflow.db.pending）

**为什么先做这个**：上一轮的恢复只能产出副本，而应用只认 `cache_dir/wanflow.db`，副本打不开——不接换库，「跨设备迁移」就是死的。`--with-media` 之后再做，否则带着照片的包同样无法落地。

**机制**
- 恢复勾选「直接替换当前库」时走 `wanpack_restore_to_live`：先把包恢复成 `cache/wanflow.db.pending`（自包含单文件：`wal_checkpoint(TRUNCATE)` + `journal_mode=DELETE`）。
- 下次启动在 `db::init` **之前**：`integrity_check` 通过 → 旧库改名 `wanflow.db.bak-<ts>` → 清掉旧库的 `-wal`/`-shm` → pending 改名 `wanflow.db` → 打开并升级表结构 → 写 `wanflow.db.swapped` 标记。
- 待换库不是合法 WanFlow 库时：改名 `wanflow.db.pending.rejected`，**原库不动**，启动日志报错。
- 界面重启前提示一次（读标记后即删）；「立即重启」调 `app.restart()`。

**验证**
- `cargo test`：72 passed / 2 ignored。新增 3 条：换库后 live 是新库、备份保留旧数据、旧 WAL 被清；坏 pending 被隔离且原库不变；`restore_to_pending → apply_pending_swap` 端到端。
- `npm run build` 通过；截图 `docs/shots/wanpack-replace-live-1440.jpg`。

**回滚**：`git revert <sha>`。已经换过库的机器可以用 `wanflow.db.bak-<ts>` 换回去。

**别踩**
- 换库发生在 `db::init` 之前，任何新的启动期初始化都别抢在它前面打开库。
- pending 必须是无 WAL 的单文件；`restore()` 里的 `journal_mode=DELETE` 就是为这个加的，别删。

## 2026-11-23 · 可用性清理第三波（智能面板入选区 / 历史逐条撤销 / 键盘焦点与选区打通）

**为什么**：`docs/PLAN-usability-v0.2.4.md` 里三条「说得到、做不到」的承诺。
智能面板的结果只能看（点开一张大图就没了），想批量处理还得回主界面重新找；
历史抽屉写着「全部可撤销」，后端只有单步 `undo_last`，而且抽屉里的 ○/● 撤销完不刷新，永远是死的；
网格的焦点游标和选区是两套状态，方向键能移动却选不中，Shift 也只能加区间、缩不回去。

**机制**
- 智能面板：`SmartPanel` 新增 `select` 事件，语义搜索 / 智能精选 / 对话选片 / 精选集详情四处的结果都能「加入选区（N 张）」，`App` 收到后并入 `selection` 并关面板（`onSmartSelect`）。
- 历史：
  - 后端把单步撤销拆成 `mark_undone_conn / mark_redone_conn`，新增 `undo_to(action_id)`：点有效的条目 = 撤销到这条之前，点已撤销的条目 = 重做到这条，回执带步数。
  - **真 bug**：「智能初筛」除了写 verdicts 还写了 `suggestions.status='applied'`，那一步不在事件流里——以前撤销只翻转 `actions.undone`，建议不会回来。现在撤销时显式放回 `pending`（仅当这张照片身上没有别的有效决策），重做时再标回 `applied`。
  - 抽屉每行加「撤到此处 / 重做到此」，撤销后 `refreshHistory()` 重拉列表；不给头部按钮加 `disabled`（列表是一页 100 条的窗口，页内全撤销不代表库里没有更早的动作，禁用会骗人）。
- 网格：`range` 事件带 `replace | add` 模式——Shift+方向键、Shift+点击、Esc 都走 replace，区间能缩能清；容器补 `role="listbox"` + `aria-multiselectable` + `aria-activedescendant`（单元格不进 Tab 序，读屏跟住游标）；`keyTarget()` 让 P/X/U/星级在没有选区时作用于焦点那一张、有选区时作用于整个选区（与底部 Dock 同一个口径，不再「同一个键两种含义」）。

**验证**
- `cd src-tauri && cargo test`：**88 passed / 0 failed / 2 ignored**（新增 3 条：`undo_to_steps_back_through_a_range`、`undo_to_on_an_undone_entry_redoes_to_there`、`undoing_suggestion_apply_puts_suggestions_back`）。
- `npm run build`：通过（CSS 79.38 kB / gzip 13.96 kB，JS 233.92 kB / gzip 84.27 kB）。
- `npx tsc --noEmit`：只剩既有的 `src/main.ts(2,17) Cannot find module './App.vue'`（缺 SFC shim，本轮未引入）。
- 设计自检：改动过的 `.vue` 里零 hex / 零 rgb（AGENTS.md 那条 grep 无输出）。

**没做 / 已知**
- 前端仍无测试框架，这三处只有 build + 代码走查；真机要走一遍：面板里点「加入选区」→ Dock 出现、数量对；历史抽屉点中间那条 → 回执报步数、○/● 立刻变；Esc 之后网格里 Shift+← 能缩选区；有选区时按 P 应作用于整个选区。
- 导入 / 打包 / 导出 / 换库不在撤销范围（抽屉里已写明），本轮没有扩展撤销覆盖面。
- 已提交：`bb68d39`（代码）+ `de6f090`（收工记录）+ `461fbf1`（版本抬到 0.2.8）。dmg 已出：`src-tauri/target/release/bundle/dmg/WanFlow_0.2.8_aarch64.dmg`，18,001,545 B（17.17 MiB），sha256 `bff1fc0f0dbf916076a7ca3f…`；未签名/未公证，与 0.2.3 那轮一致。标签 `v0.2.8` 已打（annotated，指向 `ee3ee70`，**本地未推送**）；`/Applications/WanFlow.app` 已换成 0.2.8（旧版备份 `/tmp/WanFlow.app.bak-20261123-224800`）。

**回滚**：`git checkout -- src-tauri/src/commands.rs src-tauri/src/lib.rs src/App.vue src/api.ts src/components/HistoryDrawer.vue src/components/PhotoGrid.vue src/components/SmartPanel.vue src/styles.css`（纯代码改动，无库结构变更）。


## 2026-12-02 · Antigravity · 开发机（macOS）—— 工程基建（vue-tsc / ESLint / Prettier / rustfmt）

**做到哪**：补齐前端类型检查与代码检查、格式化配置与 Rust `rustfmt.toml`，并把 `typecheck` + `lint` 接入 CI；零全量重排噪音。

**新增 / 改动**
- 开发依赖（`package.json` + `package-lock.json`，npm 安装）：`vue-tsc`、`eslint`、`@eslint/js`、`typescript-eslint`、`eslint-plugin-vue`、`eslint-config-prettier`、`globals`、`prettier`。
- 配置文件：新增 `eslint.config.js`（flat config，Vue 3 essential + typescript-eslint + prettier 消冲突）、`.prettierrc`、`.prettierignore`、`src-tauri/rustfmt.toml`（仅使用稳定版选项）。
- 脚本（`package.json`）：`typecheck`、`lint`、`format`、`format:check`、`fmt:rust`、`fmt:rust:check`。
- CI（`.github/workflows/ci.yml`）：原「类型检查 + 构建」拆分并真正执行 `npm run typecheck`、`npm run lint`、`npm run build`。
- **`vue-tsc` 首跑抓出并顺手修复的两处真 bug + 1 处缺字段**：
  - `src/components/SuggestionsPanel.vue:62`：`byRule` 为 `Map`，原 `v-for="(list, rule) in byRule"` 在 Vue 3 中解出 `(entryTuple, index)`，导致分组标题与列表项渲染错位，改为 `v-for="[rule, list] in byRule"`。
  - `src/App.vue:643`：`topbarBusy` 误写 `scan.running || analyze.running`（Ref 漏 `.value`，恒为 `undefined`），改为 `scan.value.running || analyze.value.running`。
  - `src/App.vue:51`：`ScanDone` 补齐 `cancelled?: boolean`。
- **ESLint 最小清理（零行为变化）**：清除死变量/未用导入（`FamilyPanel.vue` `summary`、`ImportModal.vue` `savingPass`、`SuggestionsPanel.vue` `onMounted`），去掉 `FamilyPanel.vue` 多余 `as any`，4 处三元语句改为 `if/else`（`App.vue`、`DupPanel.vue`、`SuggestionsPanel.vue`）。

**验证方式**
```bash
npm run typecheck                                        # 0 errors
npm run lint                                             # 0 errors, 0 warnings
npx prettier --check eslint.config.js .prettierrc        # passed
npm run build                                            # ✓ built in 828ms
cd src-tauri && cargo test                               # 88 passed; 0 failed; 2 ignored
git diff --name-only | grep '\.vue$' | xargs grep -nE '#[0-9a-fA-F]{3,8}\b|\brgba?\(' || echo "✓ 本次改动无硬编码颜色"
```

**别踩**
- 存量前端与 Rust 文件未做一次性全量格式化，避免污染 `git blame`；不要直接把 `format:check` / `fmt:rust:check` 设为全仓阻断，改哪个文件格式化哪个文件即可。
- `AGENTS.md` / `STATE.md` / `HANDOFF.md` 等手工排版的 Markdown 已在 `.prettierignore` 中排除（`*.md`）。

**回滚**：`git revert <sha>`（纯开发工具链配置与 5 处前端最小修复，不动数据库、不碰原图）。


## 2026-12-02 · Antigravity · 开发机（macOS）—— v0.3 / M4 / P2 五项连推（1–6 逐步完成）

**做到哪**：在工程基建（`f1ec2ba`）之上按序完成 5 个独立功能提交，并推送 `origin/main` 触发 GitHub CI 验证：
1. `3727b23` **标签 v1.1**：`commands.rs` 批量回填 `MediaItem.tags`（不改 `MEDIA_COLS` 列序）；`PhotoGrid.vue` 左下角展示标签 chip（最多 2 枚 + `+N`，点击即按标签筛选）；`App.vue` + `styles.css` 网格顶部常驻 `.subbar` 标签筛选条；新增 Rust 单测 `list_media_attaches_tags_and_respects_undo`。
2. `aed14d5` **批量移出精选集 + 按精选集浏览**：`ListQuery` 新增 `album_id` 过滤与单测 `list_media_filters_by_album_and_reflects_remove`；`AlbumModal.vue` 增「移出所选」；`App.vue` 筛选条增加精选集 pills、Dock 增加「移出本册」及 ⌘K 精选集筛选命令；`SmartPanel.vue` 增「网格浏览」直跳入口。
3. `f6dceb9` **`.wanpack --with-media` 二期**：`wanpack.rs` 升级为 64 KB 分块流式 `ZipStreamWriter` + 索引式 `ZipIndex`（零新增 crate 依赖、大库不 OOM）；支持可选打入原片、解包原片逐文件 SHA256/CRC32 校验、恢复 dry-run 预览；兼容一期 metadata-only 包；新增单测 `pack_with_media_roundtrip_and_dry_run_restore`。
4. `c76a514` **M4 本地 ONNX 美学质量模型**：新增 `src-tauri/src/quality_onnx.rs`（复用 `ort` + `ndarray`，兼容 NIMA 10 档分布与 MUSIQ 单标量、自适应 NCHW/NHWC 输入，支持一键下载 ~12.9 MB `nima_mobilenet_aesthetic.onnx` 或导入本地 `.onnx`，未装模型静默回退纯 CV）；`db.rs` 轻量迁移 `aesthetic` / `quality_model` 列；`analyze.rs` 融合 55% ONNX + 45% CV 并支持切模型后自动重评；`SmartPanel.vue` 展示引擎状态与下载/导入入口；新增 5 条离线单测。
5. `0b50853` **P2 体验打磨**：`TimeModal` / `ExportModal` / `Storyline` 去掉 `dry-run` / 清晰度术语；`Storyline` 左栏、窄屏日签、完成页常驻导入按钮；右侧「精选册」支持点开整页查看并逐张移出（转待定、支持 ⌘Z 撤销）。

**验证方式**
```bash
npm run typecheck                                        # 0 errors
npm run lint                                             # 0 errors, 0 warnings
npm run build                                            # ✓ built
cd src-tauri && cargo test                               # 96 passed; 0 failed; 2 ignored
```

**回滚**：按功能单独 `git revert <sha>`（`0b50853` / `c76a514` / `f6dceb9` / `aed14d5` / `3727b23` / `f1ec2ba`）；均不改动用户原图，DB 新增列为向后兼容的 `ALTER TABLE ADD COLUMN`。

**未提交的改动**：无（仅未跟踪的 `.mimosa/`，勿动）。
