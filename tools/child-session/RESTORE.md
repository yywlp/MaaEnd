# 上游更新后如何恢复「内置子会话」

> 这套改动放在 `tools/child-session/MXU/`（完整源码，不再是 patch 文件）。
> 上游 MXU 更新时，需要把改动搬到新版 MXU 源码上。
> 最后更新：2027-01-01（已内置到 MaaEnd `v3.8.0` / `8b05da62`，上游内嵌 MXU 仍为 `v2.14.0-beta.2` / `7b92af4`）

## 版本记录

- **2027-01-01 / MaaEnd v3.8.0**：官方只更新了任务资源和启动器（`v3.7.1 → v3.8.0` 的 1 个提交是 GiftOperator 任务修复），没有升级 MXU，也没有改 `tools/child-session` 或 `.github/workflows/install.yml`。安装版 `MaaEnd.exe` 的哈希与 `v3.7.1` 官方构建相同，仍是内嵌 MXU `v2.14.0-beta.2`。因此直接在现有 `child-session-v2.14.0-beta.2` 分支（`2ed75a9`，含隐藏 RDP 宿主修复）上重新构建：前端 `tsc --noEmit`、`vite build` 通过，Rust release 构建通过；补丁源码相比 `v3.7.1` 没有变化。安装了新的本地构建并备份官方 `v3.8.0` exe；启动日志确认当前版本 `v3.8.0`、更新检查 `有更新=false`，初始子会话页面显示正常。注意：官方自动更新会再次用未内置子会话的 exe 覆盖本地构建，更新后需重跑构建安装。
- **2026-12-30 / MaaEnd v3.7.1**：官方把内嵌 MXU 从 `v2.14.0-beta.1` 升到 `v2.14.0-beta.2`（11 个上游提交，主要是新任务卡片/下拉框、Windows 窗口句柄与重启修复、任务分享、配置草稿修复）。在 `v2.14.0-beta.2` 上重放 4 个子会话提交 `18da8de → 9726c79 → df587ac → 3c679c0`，并补上之前只在发布树里的宿主隐藏修复 `2ed75a9`。仅 `commands/system.rs`（旧补丁在文件尾追加命令，撞上上游新增单测）和 `lib.rs`（命令注册相邻）冲突，均保留双方内容。新版换了 `DeviceSelector.tsx` / `ResourceSelector.tsx` 为 `ui/SelectDropdown.tsx`，旧的 `childSession` 页面分支、标签和设置合并后无需额外改代码；`pnpm tsc` 与 `vite build` 通过。
- **2026-12-25 / MaaEnd v3.7.0**：从 MXU `v2.13.0-beta.3` 移植并适配 3.7 UI。

---

## 当前用到的东西

```
tools/child-session/
├── Build-WindowsChildSession.ps1   # 构建脚本：直接编译 MXU/ 下的源码
├── MXU/                            # 带内置子会话的 MXU 完整源码（基于 v2.14.0-beta.2）
├── README.md
└── RESTORE.md
```

`MXU/` 里的改动相对上游（`git diff` 思路）：

| 文件 | 性质 |
|---|---|
| `src-tauri/src/commands/child_session_rdp.rs` | 新增：RDP ActiveX 宿主 |
| `src-tauri/src/commands/child_session.rs` | 新增：命令、坐标换算、任务报告 |
| `src/components/ChildSessionPage.tsx` | 新增：子会话页面 |
| `src/utils/childSessionRelay.ts` | 新增：分身内进度回报 |
| `child-session/Start-MaaEndChildSession.ps1` | 新增：启动脚本（内嵌进 exe） |
| `pnpm-workspace.yaml` | 新增：pnpm 工作区配置 |
| `src-tauri/src/lib.rs` | 注册命令；窗口 `Destroyed` 注销子会话 |
| `src-tauri/src/commands/mod.rs` | 声明子会话模块 |
| `src-tauri/src/commands/system.rs` | `start_child_session` + CLI `--child-session-run` |
| `src-tauri/Cargo.toml` | `windows` crate 加 `Win32_UI_HiDpi` 等 feature |
| `src/App.tsx` | `childSession` 页面分支（含 `<TabBar />`） |
| `src/components/TabBar.tsx` | 「子会话」标签 |
| `src/components/Toolbar.tsx` | （删旧的「分身预览」按钮） |
| `src/components/settings/GeneralSection.tsx` | 「在分身中运行任务」设置 |
| `src/stores/appStore.ts` / `types.ts` | `PageView` 加 `'childSession'` 等 |
| `src/i18n/locales/*.ts` | 5 语言文案 |

---

## 上游 MXU 更新后怎么做

### 方案 A（推荐）：把上游新版覆盖进来，再补上我们的文件

1. 记下当前 `MXU/` 里相对上游的差异（上面那张表）。
2. 下载新版 MXU 源码（或 `git clone` 到临时目录并 checkout 对应 tag）。
3. 用新版覆盖 `tools/child-session/MXU/`。
4. 按上表把新增文件拷回来，再合入被修改的那些文件（对照 git diff / 冲突点见下）。

### 方案 B：用 git 合并

如果保留着 MXU 的 git 历史（本地有 `git clone`），在那边：

```bash
git checkout -b child-session-<新版本> <新版本 tag>
git cherry-pick <我们的提交>   # 会冲突时手动解
```

再把结果导出成目录覆盖 `tools/child-session/MXU/`：

```bash
git archive HEAD | tar -x -C /f/MaaEnd-ChildSession-src/MaaEnd/tools/child-session/MXU
```

---

## 冲突时怎么合

按冲突概率从高到低：

| 文件 | 合并要点 |
|---|---|
| `TabBar.tsx` | 在 `{/* 新建标签按钮 */}` 后面插入「子会话」标签；store 解构里要加 `currentPage` |
| `App.tsx` | 找 `if (currentPage === 'childSession')` 分支，确认里面有 `<TabBar />` |
| `system.rs` | 保留 `skip_startup_tasks` 和 `child_session_run` 两个 CLI 参数；`start_child_session` 整体是新增的 |
| `appStore.ts` | 同时保留 `captureRunLog(...)` 和 `relayChildSessionLog(...)` |
| `child_session.rs` | 上游把 `task_results` 从 `bool` 改成了 `TaskOutcome` 枚举时，`failed_task_ids` 要写成 `Some(&TaskOutcome::Failed)` |
| `i18n/locales/*.ts` | 把 `childSession*` / `childSessionPreview*`（已删）相关键按新版结构补回去 |
| `Cargo.toml` | 确认 `windows` features 里还有 `Win32_UI_HiDpi` |

**可以直接整文件拷贝的**（新增文件，基本不会冲突）：
`child_session_rdp.rs`、`child_session.rs`、`ChildSessionPage.tsx`、`childSessionRelay.ts`、
`child-session/Start-MaaEndChildSession.ps1`、`pnpm-workspace.yaml`

---

## 构建验证

```powershell
./tools/child-session/Build-WindowsChildSession.ps1 -InstallDir ./install
```

产物：`<InstallDir>/MaaEnd.exe`（来自 `tools/child-session/MXU/src-tauri/target/release/mxu.exe`）。

本地开发时也可以直接在 `tools/child-session/MXU/` 里：

```bash
pnpm install && pnpm build
cargo build --release --locked --features tauri/custom-protocol --manifest-path src-tauri/Cargo.toml
```

环境变量（VS Dev Shell + 便携 SDK）参考 `F:\MaaEnd-ChildSession-src\build-windows-F.ps1`。

---

## 已知行为（改之前先看）

- 「启动」：RDP ActiveX 建子会话 → 释放脚本 → Task Scheduler 在子会话里起 MaaEnd → 脚本回传 PID。
- 「停止」/ 关窗口：`WTSLogoffSession` 注销子会话（连同分身里的程序）。
- 最小化到托盘：不影响分身。
- 会话分辨率在首次连接时固定，连接后不能改。
- 详见 `README.md` 的「踩过的坑」。
