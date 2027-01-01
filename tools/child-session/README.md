# 内置子会话（桌面分身）

在 MaaEnd 的客户端窗口里直接看到并操作 Windows 子会话（「分身」）。
改编自 [MaaXYZ/MXU](https://github.com/MaaXYZ/MXU) `v2.14.0-beta.2`（`7b92af4`，MaaEnd `v3.8.0` 的内嵌 MXU 仍是此版本），完整源码在 `tools/child-session/MXU/`。

## 为什么用它

- **不占用当前桌面**：任务跑在独立的 Windows 子会话里，有自己的桌面、窗口和鼠标键盘；
  主桌面可以照常打游戏、看视频、办公，不会被任务抢占鼠标。
- **画面嵌在主窗口里**：TabBar 的「子会话」标签切过去就能看画面，不是单独窗口、没有托盘图标。
- **退出干净**：停止或关掉 MaaEnd 会注销子会话，里面的 MaaEnd 和游戏一起退出。
- **已有功能全都在**：任务队列、配置、日志、资源照常，分身里跑的就是同版本 MaaEnd 本体。

前提：Windows x64、管理员权限启动、Windows 10/11 专业版及以上（家庭版不支持子会话）。

## 功能

- **页面**：客户端 TabBar 多了一个「子会话」标签，和配置标签同层；顶栏始终保留，可随时切回。
- **启动 / 停止**：启动时用 RDP ActiveX 建立子会话，把 MaaEnd 投进去跑任务；停止时断开预览并注销整个子会话。
- **关闭窗口**：直接关 MaaEnd 也会注销子会话；最小化到托盘不影响分身。
- **仅查看**：默认禁用分身画面内的鼠标键盘输入，可切换。
- **设置**：「在分身中运行任务」开关，以及「分身中自动关闭的干扰程序」列表。

运行时不需要 ParaDesk，也没有独立预览窗口或托盘图标。

## 目录

```
tools/child-session/
├── Build-WindowsChildSession.ps1   # 构建：编译 MXU → 产物换名 MaaEnd.exe
├── README.md                       # 本文件
├── RESTORE.md                      # 上游更新后如何把改动同步过来
└── MXU/                            # 带内置子会话的 MXU 完整源码
```

### MXU 里新增/改动的关键文件

| 文件 | 作用 |
|---|---|
| `src-tauri/src/commands/child_session_rdp.rs` | ATL 宿主 + mstscax 托管、连接、显隐、仅查看、注销子会话 |
| `src-tauri/src/commands/child_session.rs` | `control_child_session_preview` 命令（status/embed/park/view-only/close）、CSS→物理像素换算 |
| `src/components/ChildSessionPage.tsx` | 「子会话」页面：顶栏状态+启动/停止、16:9 预览区、设置+仅查看 |
| `src/components/TabBar.tsx` | 「子会话」标签 |
| `child-session/Start-MaaEndChildSession.ps1` | 启动脚本（内嵌进 exe，运行时释放） |

实现思路：用 `atl.dll` 的 `AtlAxWin` 托起 `mstscax.dll` 的 `MsRdpClient9NotSafeForScripting`
（CLSID `{8B918B82-7985-4C24-89DF-C33AD2BBFBCD}`），通过
`IMsRdpExtendedSettings.Property["ConnectToChildSession"]=true` 直连 Windows 子会话。
RDP 控件是主窗口的 `WS_CHILD` 子窗口，靠给 WebView2「挖洞」显示。

## 构建

在 Windows x64 的 Visual Studio 开发终端里（需要 PowerShell 7、Node.js 24、pnpm 10、Rust MSVC 工具链、Windows SDK）：

```powershell
./tools/child-session/Build-WindowsChildSession.ps1 -InstallDir ./install
```

`-InstallDir` 是一个已解压的 MaaEnd 安装目录（含 `interface.json`）。
脚本会在 `tools/child-session/MXU/` 里编译前端与 Rust，然后把 `src-tauri/target/release/mxu.exe` 复制成
`<InstallDir>/MaaEnd.exe`。

CI 会在 Windows x64 构建里自动调用它（见 `.github/workflows/install.yml`）。

## 使用

以管理员身份启动 MaaEnd（子会话需要提权）：

1. 点 TabBar 的「子会话」标签
2. 点「启动」——会建立子会话并显示画面
3. 回到配置标签页，按正常流程开始任务；若开启了「在分身中运行任务」，任务会在分身里执行

日志会在主窗口的「运行日志」里显示带分身标记的进度和结果。

## 已知限制

- 画面与预览槽之间可能有少量像素偏移（DPI 相关），不影响功能；
- 窗口最大化后预览不会立刻跟随缩放，切一下标签页会重新对齐；
- 需要支持 Windows 子会话的 Windows 10/11 专业版及以上（家庭版不支持）。

## 踩过的坑（改这个模块前务必看）

1. **`WS_CHILD` 形态下画面全黑**：不是 z 序问题，是 WebView2 用 DirectComposition 渲染，兄弟 HWND 会被盖住。
   解决办法是在 webview 窗口上用 `SetWindowRgn` 把预览区「挖掉」（`punch_webview_hole`），收起时恢复。
2. **必须在 DPI-unaware 上下文中创建宿主窗口**（`SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE)`），
   否则 150% 缩放时画面会缩在角落。
3. **`IMsRdpExtendedSettings` 的 IID 是 `{302D8188-0052-4807-806A-362B628F9AC5}`**，
   vtable 中 `_set_Property` 在槽位 3、`_get_Property` 在 4。
4. **凭据**：`UserName` + `AdvancedSettings9.ClearTextPassword`，密码从 Windows 凭据管理器读取
   （`maaend/child-session/localhost`，兼容 `ok-script/child-session/localhost`）。
5. **不要改会话分辨率**：`UpdateSessionDisplaySettings` 在子会话返回 `E_UNEXPECTED`；
   `Reconnect` / 改 `DesktopWidth/Height` 会触发重新登录并被拒绝。
6. **注销子会话用 `WTSLogoffSession` API**，不要用 `logoff.exe`（会弹黑色控制台窗口）。
7. 残留的 disconnected 子会话要在连接前注销，否则新连接会被拒绝。
8. `window.innerHeight` 在窗口最大化时可能被报成物理像素（本机 1392，实际 CSS 高度约 892），
   布局不要依赖它做精确计算。
