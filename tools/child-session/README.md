# Windows x64 桌面分身

Windows x64 的安装流水线会在 `install` 中打包带分身开关的 MXU 和 ParaDesk。构建脚本检出固定提交并应用本目录里的两个补丁。默认缓存目录按上游提交和补丁内容区分，改补丁后会使用新的检出目录。手动传入 `-BuildRoot` 时，脚本会保留其中的现有检出目录。

构建结束后，如需释放磁盘空间，可以删除 `.cache/child-session` 下不再使用的检出目录。下次用到时会重新检出并构建。

本地如已有准备好的 MaaEnd 安装目录，可以在 Windows x64 的 Visual Studio 开发终端运行以下命令。需要 PowerShell 7、Node.js、pnpm、Rust MSVC 工具链、Windows SDK 和 .NET SDK。

```powershell
./tools/child-session/Build-WindowsChildSession.ps1 -InstallDir ./install
```

脚本会替换目标目录中的 `MaaEnd.exe`，并加入 `child-session` 和 `View-Desktop-Session.cmd`。建议将目标设为用于构建的暂存目录。

以管理员身份启动构建版，在「设置 → 常规」开启「在桌面分身中运行」，选用「电脑端-前台」并点「开始任务」。分身中的 MaaEnd 使用独立运行目录和启动时的任务配置副本。预览默认仅查看。开启「允许手动操作分身」后，下次启动分身任务时可以在预览窗口里使用键鼠。正在运行时，可通过 ParaDesk 的「仅查看」切换临时接管。可运行 `View-Desktop-Session.cmd` 把已启动的预览带到前面。

在 ParaDesk 托盘里选择「退出并关闭分身」会注销分身并结束其中的程序。关闭「关闭桌面前确认」后，这一步不会再弹确认。如果 Windows 在 30 秒内没有完成注销，ParaDesk 会提示超时并保留界面，Windows 仍可能继续注销。需要保留任务时，使用「收起」。命令行 `--quit` 仍然只退出 ParaDesk，分身里的程序继续运行。
