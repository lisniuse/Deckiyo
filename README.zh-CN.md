<p align="center">
  <img src="assets/pilot.svg" width="76" alt="PilotDeck 图标">
</p>

<h1 align="center">PilotDeck</h1>

<p align="center"><strong>为 CodeWhale 编程智能体打造的原生桌面客户端</strong></p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 ·
  <a href="https://github.com/lisniuse/PilotDeck/releases">下载</a> ·
  <a href="docs/guide.zh-CN.md">使用指南</a>
</p>

打开项目，接着上次的 CodeWhale 会话继续工作。你可以在同一个窗口里阅读回复、查看智能体读写了哪些文件、管理模型、供应商和权限。PilotDeck 支持 Windows、macOS 和 Linux。

![深色主题下的项目会话树、工具调用、Markdown 表格与代码块](docs/screenshots/chat-zh.png)

## 性能与体积

PilotDeck 使用 Rust 和 CPUI，由 CPU 直接绘制界面。图标、主题和语言包都内置在单个可执行文件里，客户端启动无需 WebView 或独立的 JavaScript 运行时。CodeWhale 探测、会话扫描和更新检查都在后台进行。

| Windows x64 优化构建 | 本机实测 |
| --- | ---: |
| 可执行文件体积 | **13.07 MiB** |
| 启动到主窗口可见 | 中位数 **156 毫秒** |
| 空闲工作集内存 | 中位数 **31.45 MiB** |

<details>
<summary>测试环境与复测方法</summary>

使用尚未发布的 0.2.0 开发版，在 Windows 11 专业版（内部版本 26300）、Ryzen 7 9800X3D 上测试。预热一次后测量 10 次，使用隔离配置、空会话列表，关闭自动检查，未运行 CodeWhale。计时从启动进程开始，到主窗口可见为止，10 次结果在 141 至 169 毫秒之间。窗口出现 5 秒后采集进程工作集。以上数据只衡量桌面客户端，模型响应时间还取决于供应商、网络和任务。

在 Windows 上编译 Release 版本后，可使用 PowerShell 7 运行[复测脚本](scripts/measure-windows.ps1)。

```powershell
pwsh -NoProfile -File ./scripts/measure-windows.ps1
```

</details>

## 快速开始

1. 从 [PilotDeck 发布页](https://github.com/lisniuse/PilotDeck/releases) 下载对应平台的版本，或者[从源码构建](#从源码构建)。
2. 首次启动默认使用英文。点击左下角齿轮，在 **Settings → General → Language** 中选择「简体中文」。
3. 安装 [CodeWhale](https://github.com/codewhale-hq/CodeWhale/releases)。PilotDeck 会从 `PATH` 和常用安装目录查找程序。若未找到，可以在「设置 → CodeWhale」中下载，解压后选择可执行文件并保存路径。
4. 打开「设置 → 通用 → 供应商与模型」，确认要使用的供应商和模型。这里保存的修改会更新 CodeWhale 自己的配置。可以为支持 API Key 的供应商填写密钥，也可以沿用 CodeWhale 已有的登录凭据。
5. 在标题栏选择项目文件夹。建议先用「只读分析」问一句「这个项目在哪里加载配置？」然后展开工具调用，查看智能体读取了哪些文件。

每个平台只需要一个 PilotDeck 可执行文件。CodeWhale 作为独立引擎运行，本版使用 `0.10.5` 做了集成测试。已安装 CodeWhale 的用户可以沿用已有配置和凭据。

![浅色主题首页，可按工作区浏览历史会话，在发送按钮旁选择模型](docs/screenshots/home-zh.png)

## 日常使用

| 想做什么 | 如何操作 |
| --- | --- |
| 并行处理多个任务 | 在一个会话运行时点击「新建会话」或按 **Ctrl + N**，即可发送另一个任务。侧栏显示运行数量和未读标记，同一会话内按轮次发送。 |
| 添加文件和截图 | 将文件或图片拖到输入框，或按 **Ctrl + V**（macOS 上用 **Command + V**），也可点回形针多选文件。点击 **×** 移除附件。识图需要支持图片的模型，普通文件需要文件读取工具。 |
| 复制消息和查看时间 | 用户气泡下方可以复制消息。鼠标悬停在回复区域时，会显示该轮的本地完成日期和时间。缺少时间记录的历史回复会留空。 |
| 继续之前的会话 | 在「置顶」「项目」或「最近」中选择会话，即可回到原工作区并使用原会话 ID 续聊。 |
| 阅读长回复 | 回复以 Markdown 流式显示。展开工具调用或引擎提供的思考过程，点击聊天区边缘的短横线跳转到对应轮次。 |
| 切换模型和思考强度 | 点击发送按钮旁的模型名称，在同一弹层选择模型并调节滑杆。∞ 对应 CodeWhale 的自动档。 |
| 修改正在处理的消息 | 点击用户气泡下的铅笔，停止任务并把原文退回输入框。已有草稿会保留在原文下方。 |
| 核对会话操作 | 在会话标题栏打开执行记录，查看文件变更、审批、失败次数和词元用量。 |
| 检查引擎配置 | 在「配置」中点击「配置检查」，查看凭据和服务地址是否存在问题。 |
| 在后台继续运行 | 关闭窗口时选择「最小化到托盘」。勾选「记住我的选择」后，仍可在「设置 → 通用」中修改。 |

按 **Enter** 发送，**Shift + Enter** 换行。**Ctrl + N** 新建会话，**Ctrl + K** 搜索，**Ctrl + O** 打开工作区，**Ctrl + ,** 打开设置。macOS 使用 **Command** 代替 Ctrl。

切换会话时，未发送的草稿暂存在内存中。停止或撤回只作用于当前会话。多个会话共享同一工作区时，修改相同文件可能产生冲突。

点击已发送附件的文件名可以查看内容。文件链接指向原始位置。普通会话的剪贴板截图保存在 `~/.pilot-deck/attachments/sent/`，删除会话时一并清理。临时会话不会保存永久副本。

「供应商与模型」中的「API 协议」作用于该供应商下的所有模型。自定义接口可选 Chat Completions、Responses、Anthropic Messages 和 Gemini GenerateContent。内置供应商的可选范围由 CodeWhale 决定。

## 新建会话与置顶

点击「新建会话」选择工作方式。

- **不在项目中工作** 会在 `~/.pilot-deck/workspace/` 下创建独立目录，重启后保留会话和文件。
- **新建临时会话** 会在同一位置创建临时目录。退出应用时删除该目录、其中的文件和匹配的 CodeWhale 会话快照。最小化到托盘会保留它们，异常退出后下次启动时补清理。引擎共享日志和供应商记录可能保留。
- **新建指定目录会话** 支持按目录名或路径搜索，也可以浏览并选择其他目录。

右键点击会话或文件夹可以置顶和取消置顶。三个分组可以分别折叠。「最近」按最后活动时间倒序显示所有未置顶会话，包括已置顶文件夹内的会话。置顶临时会话不会延长其保留时间。

将文件夹拖到主窗口即可添加到「项目」，点击空项目可以开始会话。右键点击「项目」或「置顶」里的文件夹，可在资源管理器或终端中打开。进入「设置 → 编辑器」添加一个或多个可信的编辑器，填写名称和可执行文件路径，保存后右键菜单会为每个编辑器显示独立入口。

## 搜索会话

按 **Ctrl + K**（macOS 上用 **Command + K**），在本地搜索标题、工作区路径、提问和回复。鼠标悬停或用 **↑**、**↓** 选择会话，右侧会预览最近一轮匹配的问答。点击结果或按 **Enter** 打开会话。按 **Esc** 关闭搜索并保留草稿。

![按项目分组的搜索结果、关键词高亮和 Markdown 问答预览](docs/screenshots/search-zh.png)

同一用户配置只打开一个 PilotDeck 实例。再次启动会唤醒已有窗口，包括隐藏到托盘的窗口，保留当前工作区和输入框草稿。

## 技能、MCP 和定时任务

- **技能管理**连接服务后展示 CodeWhale 识别的技能和启用状态，支持启停、检查、更新或卸载。离线时仍能搜索和阅读本地项目、用户和内置技能，点击「连接管理」可重新连接。
- **MCP 管理**支持添加 HTTP、SSE 和本地 stdio 服务，可测试连接、查看工具、启停或移除服务。变更直接写入 CodeWhale。令牌认证只需填写环境变量名。
- **定时任务**支持仅一次、按小时间隔、每天、每周和 Cron。新任务默认暂停，可编辑、启停、立即运行、查看运行记录或删除。

PilotDeck 默认自动启动 CodeWhale 本地服务，供技能管理和定时任务使用。服务使用临时令牌，仅监听本机。**已启用的计划可能运行并产生模型费用。** 可在「设置 → CodeWhale」查看状态、重试连接或关闭自动启动。MCP 管理和离线技能浏览可独立使用。最小化到托盘保留调度，退出应用会停止由它启动的服务。

在「设置 → 通用 → 任务通知」中分别开启桌面横幅和提示音。主窗口在前台时不自动弹窗或播放声音。后台通知会显示用户消息摘要，点击可返回对应会话。横幅默认开启，提示音默认关闭。Linux 播放提示音需要系统提供 `canberra-gtk-play`、`pw-play` 或 `paplay` 等播放器。

聊天代码块显示行号，常见语言按当前主题高亮。复制代码时不会带上行号。

## 界面与个性化

从 16 套内置主题中分别选定一套浅色和深色主题，点击标题栏图标即可切换。PilotDeck 会保留你选择的语言、主题和侧边栏宽度。

| 通用设置 | 外观 |
| --- | --- |
| ![语言、默认权限、供应商与关闭窗口行为](docs/screenshots/settings-zh.png) | ![八套浅色主题和八套深色主题](docs/screenshots/themes-zh.png) |

## 开机自启与软件更新

以下功能已加入 `main` 分支开发版。使用 0.1.0 的用户需先手动升级到包含这些功能的版本。

- 在「设置 → 通用」中开启「登录时启动 PilotDeck」，只对当前系统用户生效，默认关闭。建议先把程序放到固定目录。
- 在「设置 → 关于」查看当前版本，手动检查 GitHub 最新稳定版。默认启动时检查一次，此后运行期间每 24 小时检查一次。关闭自动检查后仍可手动检查。
- 「自动安装更新」默认关闭。开启后，客户端会下载当前平台的安装包，核对 GitHub 发布元数据中的文件大小和 SHA-256 摘要，再替换可执行文件。新版本下次启动生效，当前对话不会被打断。若程序目录不可写，请从发布页手动下载。
- 「设置 → CodeWhale」仍单独检查引擎版本。PilotDeck 自身更新不会替换 CodeWhale。

![PilotDeck 版本及自动检查、自动安装开关](docs/screenshots/updates-zh.png)

## 权限与本地数据

首次使用默认开启「只读分析」。在「设置 → 通用」调整所有会话的默认权限，或在输入框临时切换当前会话的权限。

> [!WARNING]
> 「完全访问（YOLO）」会跳过审批并关闭 CodeWhale 沙箱，允许以当前系统账户的权限运行命令、修改工作区外的文件。设为默认权限后，所有工作区的新会话和恢复的会话都会使用该权限。

- 偏好、明文聊天记录和会话别名保存在 `~/.pilot-deck/`。请妥善保管这个目录。工具读取的文件内容可能会发送给你配置的模型供应商。
- 右键重命名或删除只影响 PilotDeck 的本地记录。移除文件夹分组会保留磁盘文件和 CodeWhale 原始会话。
- 撤回消息会停止当前任务。已执行的操作无法自动回滚，已由 CodeWhale 保存或发出的内容也无法撤销。

## 从源码构建

安装 Git、稳定版 Rust 和 Cargo。Windows 需要 MSVC 与 Windows SDK，macOS 需要 Xcode Command Line Tools。Linux 需要 X11 或 Wayland 桌面环境和系统字体，托盘功能需要桌面支持 StatusNotifier。

```sh
git clone https://github.com/lisniuse/PilotDeck.git
cd PilotDeck
cargo build --release --locked
```

Windows 运行 `target/release/pilotdeck.exe`，macOS 和 Linux 运行 `target/release/pilotdeck`。启动时可将工作区路径作为第一个参数传入。

更多内容见[使用指南](docs/guide.zh-CN.md)、[贡献说明](CONTRIBUTING.md)、[安全问题反馈](SECURITY.md)和[更新日志](CHANGELOG.md)。

## 许可与致谢

PilotDeck 是独立的开源项目，采用 [GPL-3.0-or-later](LICENSE) 许可。桌面界面使用 [CPUI](https://github.com/DEEIX-AI/cpui) 构建，内置主题配色改编自 [Winc](https://github.com/DEEIX-AI/Winc)。详见[项目声明](NOTICE)和[第三方许可](licenses/)。[CodeWhale](https://github.com/codewhale-hq/CodeWhale) 引擎由其上游项目独立维护和分发。
