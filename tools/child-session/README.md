# Windows x64 桌面分身

Windows x64 的安装流水线会在 `install` 中打包带分身开关的 MXU 和 ParaDesk。构建脚本检出固定提交并应用本目录里的两个补丁。

本地如已有准备好的 MaaEnd 安装目录，可以在 Windows x64 的 Visual Studio 开发终端运行以下命令。需要 PowerShell 7、Node.js、pnpm、Rust MSVC 工具链、Windows SDK 和 .NET SDK。

```powershell
./tools/child-session/Build-WindowsChildSession.ps1 -InstallDir ./install
```

脚本会替换目标目录中的 `MaaEnd.exe`，并加入 `child-session` 和 `View-Desktop-Session.cmd`。建议将目标设为用于构建的暂存目录。

以管理员身份启动构建版，在「设置 → 常规」开启「在桌面分身中运行」，选用「电脑端-前台」并点「开始任务」。分身中的 MaaEnd 使用独立运行目录和启动时的任务配置副本。预览默认仅查看，可运行 `View-Desktop-Session.cmd` 把已启动的预览带到前面。
