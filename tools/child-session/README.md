# Windows x64 桌面分身

从 MaaEnd 启动任务时，ParaDesk 会尝试把预览缩到系统允许的最小尺寸，放到主屏工作区左上角。分身内的游戏分辨率沿用连接建立时的值。

ParaDesk 托盘里的「防止预览最小化」默认开启。开启后预览窗口不提供最小化按钮，Windows「显示桌面」可将桌面显示在预览上方。保护期间可关闭「窗口置顶」，让其他窗口盖住预览。需要正常最小化时，可在托盘取消勾选。

Windows x64 的安装流水线会在 `install` 中打包带分身开关的 MXU 和 ParaDesk。构建脚本检出固定提交并应用本目录里的两个补丁。默认缓存目录按上游提交和补丁内容区分，改补丁后会使用新的检出目录。手动传入 `-BuildRoot` 时，脚本会保留其中的现有检出目录。

构建结束后，如需释放磁盘空间，可以删除 `.cache/child-session` 下不再使用的检出目录。下次用到时会重新检出并构建。

本地如已有准备好的 MaaEnd 安装目录，可以在 Windows x64 的 Visual Studio 开发终端运行以下命令。需要 PowerShell 7、Node.js、pnpm、Rust MSVC 工具链、Windows SDK 和 .NET SDK。

```powershell
./tools/child-session/Build-WindowsChildSession.ps1 -InstallDir ./install
```

脚本会替换目标目录中的 `MaaEnd.exe`，并加入 `child-session` 和 `View-Desktop-Session.cmd`。建议将目标设为用于构建的暂存目录。

以管理员身份启动构建版，在「设置 → 常规」开启「在桌面分身中运行」，选用「电脑端-前台」并点「开始任务」。分身中运行完整的 MaaEnd，沿用现有的启动和任务队列，并使用独立运行目录及启动时的配置副本。主桌面当前任务组的「运行日志」会显示带分身标记的进度、错误和整组结果。预览默认仅查看。开启「允许手动操作分身」后，下次启动分身任务时可以在预览窗口里使用键鼠。正在运行时，可通过 ParaDesk 的「仅查看」切换临时接管。可运行 `View-Desktop-Session.cmd` 把已启动的预览带到前面。

桌面分身需要支持 Windows 子会话的 Windows 10/11 专业版及更高版本，家庭版不支持。MaaEnd 启动任务前会运行 ParaDesk 的只读环境检查，在日志中直接显示检测结果给出的原因。若显示首次配置未完成，MaaEnd 会打开 ParaDesk 主窗口。点「启动桌面」完成配置并确认系统设置改动，连接成功后回到 MaaEnd 再点「开始任务」。

在 ParaDesk 托盘里选择「退出并关闭分身」会注销分身并结束其中的程序。关闭「关闭桌面前确认」后，这一步不会再弹确认。如果 Windows 在 30 秒内没有完成注销，ParaDesk 会提示超时并保留界面，Windows 仍可能继续注销。需要保留任务时，使用「收起」。命令行 `--quit` 仍然只退出 ParaDesk，分身里的程序继续运行。
