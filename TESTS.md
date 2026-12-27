# LiteSSH Desktop 验证记录

## 2.6.2 重新配对与关闭提示

- Rust 两个目标各通过 26 项测试，Node.js 工作区通过 6 项测试。Linux 和 Windows x64 目标 Clippy 均通过。
- 在隔离的回环 SSH/SFTP 服务上，用旧 ECDSA 记录模拟服务端切换到 ED25519。验证显示新旧指纹，取消不写盘、不提交密码，外部编辑后拒绝替换，确认后备份原文件、保留其他主机并在原标签继续登录，恢复 SFTP。真实 `@revoked` 记录仍拦截认证。
- 在 Chromium 中验证勾选后按 Esc 不保存，确认后跨刷新保持，跳过单个关闭提示时退出窗口仍需确认，设置中可恢复。
- Windows x64 交叉编译，尚未在 Windows OpenSSH、WebView2 和 ConPTY 上实测。

## 2.6.1 主机验证与终端复制

- Rust 两个目标各通过 22 项测试。新增 OpenSSH 主机确认提示解析测试，拒绝不完整或无法识别的指纹。
- 通过回环 SSH 服务验证首次连接显示的 SHA256 与服务端公钥一致。检查过期请求无法确认，取消不写入主机密钥且不发出密码。确认后在单个标签完成认证并使用 SFTP 与监控，再次连接不重复询问。替换测试主机密钥后，连接被拒绝，原记录保留且没有提交密码。
- 测试密钥登录、加密私钥口令输入和终端选区复制。验证分屏下鼠标选取 SSH 输出、右键复制、全选、复制全部、Ctrl+C、Ctrl+Shift+C、Ctrl+Insert，以及没有选区时 Ctrl+C 仍发出中断字符。
- 测试环境为 Linux 的 OpenSSH 和 Chromium。Windows x64 采用交叉编译，尚未在原生 WebView2、Windows OpenSSH 和系统剪贴板上实测。

## 2.6.0 多终端工作区

在 Linux 上使用 Rust 1.92、Node.js 24 和 Chromium 运行。Rust 的两个可执行目标各通过 21 项测试，其中包含同一套共享模块测试。前端通过 6 项单元测试和一套端到端场景。

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
node --test tests/workspace.test.mjs
cargo build --locked --bins
```

### Linux 桌面联调

需要系统 OpenSSH 客户端、Bash、Python 3.10+、AsyncSSH、Playwright 和 Chromium。在仓库根目录执行以下命令。使用已有 Chromium 时可以设置 `CHROMIUM` 指向其可执行文件，省略浏览器安装步骤。

```sh
python3 -m venv /tmp/litessh-test
. /tmp/litessh-test/bin/activate
python -m pip install asyncssh playwright bcrypt
python -m playwright install chromium
python tests/desktop_smoke.py
```

- 测试在临时目录中创建独立的身份密钥、已知主机文件、连接配置和 SFTP 根目录，仅连接回环地址上的临时 SSH 服务。SSH 命令由测试服务回显，监控使用固定采样值，文件上传、下载和本地 Shell 均实际运行。
- 验证本地 PTY 不能请求远程文件、监控和 SSH 命令接口。检查切换窗格时输入目标、草稿和目录筛选隔离，验证命令历史填入后保持编辑焦点。
- 检查分屏切换、分隔线键盘调整和复位、查找计数、命令面板、粘贴预览、专注模式、深浅主题、窄窗口及批量关闭确认。
- 在多文件上传中切换窗格，核对两份文件及下载内容。队列单元测试另覆盖取消、失败重试和断开清理。
- 保存工作区后重载页面，先取消再确认恢复，检查活动终端、窗格比例和未重放旧命令。清除工作区后再次重载，确认恢复入口消失。
- 在 760 × 520 视口模拟 Windows 窗口桥接，检查最小化、最大化和关闭消息，验证取消退出不会发送确认消息。

### Windows x64

使用 MinGW-w64 交叉编译，两个目标的 Clippy 检查与发布模式构建通过。

```sh
rustup target add x86_64-pc-windows-gnu
cargo clippy --locked --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo build --locked --bins --release --target x86_64-pc-windows-gnu
```

原生 WebView2、PowerShell 和 CMD 的 ConPTY 输入、中文输入法、系统剪贴板、CNG 密码库及自动更新仍需在 Windows 实机验证。GNU 便携包需要同目录的 x64 WebView2Loader.dll，不可作为旧版的单 EXE 更新资产。

## 2.5.5 及更早版本

- Rust 单元测试、格式检查和 Clippy 通过，Linux 与 Windows x64 两种成品已构建。
- Chromium 界面联调通过：深浅主题切换和刷新后保留、字号设置、分组、右键收藏、多选打开两个真实 SSH 会话、认证状态、连接日志和本地清屏。
- 对两个真实 SSH 会话，验证点击快捷命令后才发出一条命令、仅发送到当前标签、命令栏草稿不被改变。历史回填和批量连接不会发送命令。
- GBK 终端中文往返用真实 SSH 测试服务验证；Big5 使用同一转码路径，未做独立远端联调。
- 测试未接触用户的服务器或连接资料。Windows x64 成品为交叉编译，未在用户 Windows 实机运行。
- 2.4 新增测试：严格版本/发布资产筛选，Windows x64 文件头、大小及 SHA-256 校验，原子替换逻辑与模拟启动失败回滚；界面测试覆盖提醒、稍后、确认才下载与手动解锁快捷命令。未在 Windows 实机执行自动替换。
- 2.4.1：禁用日志后，仍使用真实 OpenSSH 认证回调自动解锁；验证回调标记不会写到终端、连接失败/关闭后按钮不能发送。新增分段标记过滤与旧版日志识别单元测试，未进行 Windows 实机测试。
- 2.4.2：验证版本在页面初次渲染和 SSH 已认证时都可见；鼠标/键盘触发检查，分别验证已是最新版提示、发现新版弹窗、点稍后不会安装。Windows 成品已交叉编译，未在 Windows 实机运行。
- 2.5.0：Rust 格式检查、单元测试、Clippy 与 Windows x64 交叉编译通过。Chromium 模拟窗口桥接，验证顶栏三个按钮、八方向缩放消息、最大化状态、深浅主题和窄窗口布局；使用真实本地 OpenSSH 连接验证认证及点击版本号检查更新。未在 Windows 实机运行，WebView2 启动、真正的窗口拖动与缩放、关闭确认尚待实机验证。
- Windows x64 GNU 便携测试包随附对应架构的 WebView2Loader.dll。不要把该包中的 EXE 单独用作旧版自动更新资产。
- 2.5.1：两个 Rust 可执行目标各通过 16 项测试，并通过 Linux Clippy 和 Windows x64 交叉编译。在隔离的真实 OpenSSH 测试中验证 SOCKS5、SOCKS4a、HTTP CONNECT 传输，验证代理不可用不回退直连；在 Chromium 联调密钥连接、用户名密码连接、代理表单和通过代理读取 CPU、内存、磁盘。使用本机 SSH 服务验证应用的本地、远程、动态隧道实际转发数据、就绪标识和停止。没有在 Windows 实机验证 WebView2、代理或自动替换流程。
- 2.5.2：17 项 Rust 单元测试分别在两个目标通过，覆盖 AES-GCM 密文和目标绑定；Clippy 和 Windows x64 交叉编译通过。Chromium 联调编辑页临时密码和真实本地 SSH，模拟 Windows 密码库验证仅显式保存、连接只提交会话名、编辑不回填及确认清除。深浅色提示、默认取消、Esc、Enter 与窗口关闭回调通过 Chromium 测试。Windows CNG 加密保存与读取未在 Windows 实机验证。
- 2.5.3：Chromium 检查短表单、默认收起高级设置、短窗口保留底部操作、旧路径登记到密钥管理器后连接真实本地 SSH，以及压缩后的密码交互：取消勾选项、只在保存时写入模拟密码库。Windows 原生窗口与真实密码库仍未在 Windows 实机验证。
- 2.5.4：Rust 单元测试、Clippy、Windows x64 交叉编译通过。Chromium 实际连接隔离 SSH/SFTP 测试服务，验证密钥认证和临时密码认证均自动加载文件与 CPU/内存/磁盘，且密码认证下 SFTP 上传、下载真实成功。验证文件请求绑定会话，不读取指纹核对标签、无会话请求或已经关闭的标签。模拟界面另测窄屏、标签隔离与手动开启刷新。未做 Windows 原生窗口与 CNG 实机验证。
- 2.5.5：在 Chromium 与隔离的真实 OpenSSH/SFTP 联调，监控无需按钮或勾选、切到日志仍按时刷新、关闭会话立即停止；验证进入目录/返回上一级、根目录禁用、右键重命名和下载、删除可取消，以及 Shift+F10 键盘菜单。Rust 测试与 Windows x64 交叉编译通过，未在 Windows 实机运行。
