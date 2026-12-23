# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-23
**当前阶段：** 阶段 5（发布），P5-1 到 P5-3、P5-5 已完成，P5-4 不做，P5-6 的代码和实测已完成，只差 Windows 真机和 macOS（见“未完成的断点”）。阶段 3 和 4 已全部完成。阶段 2 只剩 P2-4 在 macOS 上的验证，阶段 1 只剩 P1-11
**下一个任务：** P5-7 发布检查（见 [PLAN.md](PLAN.md)，先写完成标准）。用户要求阶段 5 全部完成前只做本地提交，不推送，也不发布。

## 现状

- 引擎（`crates/`）：账户和登录、首次和增量同步、IDLE、断线重试、正文下载和预下载、搜索、会话、离线操作队列（已读、星标、移动、删除、文件夹的新建改名删除、手动指定特殊文件夹）、草稿的保存和上传、回复和转发、发件箱（发送、结果未知的处理、已发送副本、给原信加标记）。各部分怎么工作见 DESIGN.md 第 3 到 6 节。
- 桌面版（`apps/desktop`）：三栏界面、统一收件箱、会话、搜索、读信、附件、多选、快捷键、添加和修改账户、写信窗口、草稿、回复和转发、添加附件、发送和发件箱、设置、托盘和后台运行、新邮件通知、开机启动、主密码、日志和导出、出错界面、自动更新，中英文、三种主题（DESIGN.md 第 7、8、12 节）。
- 平时的构建总是开发版；叠加 `tauri.release.conf.json` 才是正式版，有安装包和自动更新（DESIGN.md 第 9、12 节）。版本号是 2.0.0，只写在根目录的 `Cargo.toml`。
- 命令行 `mail-cli`：`account add / list / login / remove`、`sync`、`run`、`audit`（与服务器对账，只读）、`search`、`soak`、`seed`、`fill`、`copy-to-release`（把开发版的数据和登录复制给正式版）。连测试服务器时加 `--trust tests/dovecot/certs/ca.pem`。
- 测试服务器：Docker 里的 Dovecot（`tests/dovecot/`）和进程内的假服务器（`crates/mail-test-server`），用法见 DESIGN.md 第 11 节和 CLAUDE.md。本机 Docker Desktop 不会自动启动，先运行 `docker desktop start`。
- 已知的缺口：没有撤销按钮；不能把邮件拖到文件夹上，也不能把文件夹移到别的文件夹下面；搜索结果不显示邮件在哪个文件夹，也不高亮命中的词；离开文件夹或搜索再回来时，列表回到顶部。
- Rust 由 `rust-toolchain.toml` 固定为 1.100.1。
- v1 的代码已删除，看标签 `v1.0.2`。本机根目录的 `src-tauri/` 只剩被忽略的文件，其中 `colimail.key`（更新的签名私钥）和 `oauth2_credentials.json` 在 git 里没有，**不能删**，也不要运行 `git clean -x`。
- 发布流程 `release.yml` 由 `v*.*.*` 标签触发，建草稿 release；还没有运行过。**v1.0.2 不等用户回答就会安装更新**，所以 v2 一发布，v1 的用户下次打开就会更新（DESIGN.md 第 12 节）。
- 本机编译 OpenSSL 用的 Strawberry Perl 和 NASM 在 `D:\Programs`，已设置用户环境变量 `OPENSSL_SRC_PERL` 和 `PATH`。

## 未完成的断点

- P5-6：还差两件事，本机都做不了。一是在真实的 Windows 上装 v1.0.2 再更新到 v2（要虚拟机、Windows Sandbox 或另一台电脑）；二是 macOS 的构建和更新（要推送后手动运行 `release.yml`，再要一台 Mac）。做完后给 P5-6 打勾。
- P1-11：长测命令 `mail-cli soak` 已完成，12 小时长测还没开始。**不要自行启动**，用户会在有时间时通知；届时先关闭桌面版，把 `.dev-data/soak/mail-cli.exe` 换成新构建的（现在的那份打不开迁移 0011 到 0019 之后的数据库），并问清是否用 `--feed` 往 `Colimail-Test` 写测试邮件。运行 `.dev-data/soak/mail-cli.exe`，不要直接运行 `target` 里的，否则会挡住编译。还要先加一个 Dovecot 测试账户。
- P2-4 的功能已完成，Windows 和 Linux 已验证，还差 macOS（要用户提供电脑）：用全部样本在真实界面上重跑，确认显示正常、没有脚本执行、打开和点击链接都不产生 TCP 连接。

## 未验证

怎么验证过的，看各任务提交时的本文件（`git log -p docs/v2/STATUS.md`）。下面只列还没验证的。

- **macOS 和 Linux**：界面在 macOS 上只验证了编译；Linux 上只在 WSL 的 Xvfb 里用软件渲染跑过 P2-4，没在真实桌面上测过显卡、Wayland 和输入法。P2-5 以后的界面都只在 Windows 上走过。阶段 4 为止的自动测试在 CI 的三个系统上都通过了（2026-12-23，`d398f5c`）。
- **真实的中文输入法**：写信窗口、搜索框和快捷键都只用 DevTools 模拟过组字。
- **读屏软件**全部没测。
- **P5-1**：macOS 上的托盘、通知、开机启动、单实例全部没测，连编译也没有（要等推送后的 CI），已知那里点通知只会打开主窗口，Cmd+Q 不等发件箱；真实的 Linux 桌面（只在 WSL 的 Xvfb 里用假的托盘和通知服务测过）；在真实的登录过程里随系统启动（只执行过启动项里的命令）；注销或关机时关闭数据库；资源管理器重启后托盘图标恢复；真实账户在运行期间收到新邮件（只验证了启动时补到的 1 封）；勿扰模式和全屏时 Windows 不弹横幅，只进通知中心，这是系统的规则。
- **P5-2**：macOS 全部没测；Linux 上只在 WSL 的 Xvfb 里用测试文件看过解锁界面（没有托盘、随系统启动），那里的钥匙串只跑过内存实现的测试，也没有正常关掉锁定的窗口；突然断电（只测了结束进程；关闭主密码时依赖系统钥匙串自己落盘）；低配电脑上解锁要多久；真实账户上没有启用过（故意的，只确认了没启用时一切照旧，令牌刷新后仍是明文格式）。
- **P5-3**：macOS 和 Linux 全部没测（换日志文件、导出、出错界面、打不开数据）；真实界面自己出错（用伪造的命令返回值引发）；数据库来自更新的版本、钥匙串不可用时的界面（文字和原因代码有，没有在构建版上引发过）；磁盘真的写满；长时间运行时日志有多少（P1-11 时看一眼）；真实账户只检查了正常启动和同步产生的几行日志，没有遇到真实的错误。
- **P5-6**：真实 Windows 上的安装、更新和卸载，只在 Wine 里走过，那里没有 WebView2，程序跑不起来，所以这些没看到：管理员提示和取消它、安装后自动打开、快捷方式的 AppUserModelID 和更新后的通知名称、MSI 更新保留开机启动项、有程序在后台时手动运行安装包。macOS 全部没测。`release.yml` 没有运行过，包括真实的签名私钥、代码签名和公证的步骤（没有证书）。更新通知的横幅没有看到，只确认了发出并只发一次。rpm 只构建了，没有安装过；deb 更新时的密码窗口没测。下载大文件时断网很久、系统代理没测。真实数据还没有切换到正式版，步骤在 DESIGN.md 第 9 节；CI 的 `OAUTH_CREDENTIALS_JSON`（2025-10-25 设置）和本机现在用的那份是不是同一个客户端，不知道。
- **长时间运行和网络**（P1-11 时补）：真实的休眠唤醒、拔网线；`async-imap` 在真实服务器上长时间运行；真实账户断网时的改动、限流。
- **大邮箱**：50 万封只测了数据库部分，没测连着服务器的整体耗时，也没测机械硬盘和低配电脑；一次标记或移动几十万封、几千封的超长会话、超过 1.5 GB 的邮箱没测。
- **读信**：真实邮件的显示效果没有逐封看过；系统代理下加载远程图片、macOS 的 `quarantine` 标记没测。焦点在邮件正文里时快捷键和 F6 不起作用（D-13 的代价），只能用 Tab 或鼠标。
- **账户**：内置表里各家的服务器地址没有连过；浏览器重新登录只用模拟服务器测过；没有用关掉 IMAP 的真实 Outlook 账户走过提醒；邮件地址和登录名不同的 Microsoft 账户没测；系统钥匙串在 macOS 上没测。
- **邮件操作**：服务器接受 STORE 却不保存某个标记时，本地会一直显示已改；没有 COPYUID 而且副本过一会儿才出现时，邮件会短暂消失。Gmail 里加星标后，最多 10 分钟才出现在“已加星标”里。选中的邮件被别的程序删掉后仍留在选择里。真实收件箱里的归档没测。
- **文件夹**：两个文件夹互换名字时认不出来；没认出改名时，从旧文件夹移出或删除它的改动会消失，没有提示；新建文件夹的回答丢失、又马上被别人改名时，会多出一个空文件夹。Outlook 和 GMX 上连着时改名、几十万封的文件夹、别的分隔符没测。
- **P4-1**：从真正的 Word 里复制（用的是照 Word 格式写的 HTML）。
- **P4-2**：Thunderbird 等真实程序写的草稿（用的是自己拼的邮件）；真实账户断网时写草稿、换账户、没有草稿文件夹；没有 MOVE 的服务器上，替换别的程序写的草稿时 COPY 的回答恰好丢失，“已删除”里会多一份原件。关机时系统直接结束程序，最多丢最后一秒，没有实际关机试过。
- **P4-3**：引用在 Gmail 网页版、Outlook、Apple Mail 等程序里的实际样子（只在自己的阅读区看过生成的邮件）；真实新闻邮件的引用；几 MB 的 HTML 原文；PGP 和 S/MIME 邮件的转发（签名会成为附件）。没有写尺寸的跟踪像素认不出来，会留在引用里。整页都用绝对定位排版的原文，引用里可能被裁掉。
- **P4-4**：发出的邮件在 Gmail 网页版、Outlook、Apple Mail 里的样子（只在自己的阅读区看过）；别的服务商会不会自己保存副本、要多久（超过 10 秒会出现两份）；真实服务器的限额和 greylisting、真实的发信登录被拒（用假服务器测过）；几十 MB 的邮件在慢网络上发送；关机时正在发送；macOS 上的 Cmd+Q。
- **P4-5**：用鼠标从资源管理器真正拖文件、从剪贴板真正粘贴文件（拖放用 DevTools 传真实的文件，粘贴用页面事件模拟）；在写信窗口里点开附件（只试过另存）；macOS 和 Linux 上的拖放、粘贴和选文件窗口；接近上限的邮件和真实服务器的 552、程序附件被拒；慢网络上关窗后传大草稿，期间这个账户的同步要等它（25 MB 在 1 Mbit/s 上约 5 分钟，D-62）。没用过的“其他”服务商，第一次发送时才知道大小上限。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 真实的 Linux 桌面（虚拟机或实体机），确认输入法和显卡相关问题 | P2-4 |
| 有时间时通知开始长测：关闭桌面版，电脑连续运行 12 小时，期间断网和休眠几次 | P1-11 |
| 用真实的中文输入法在写信窗口里试一遍（正文、链接和图片旁边、地址栏、主题栏） | 尽早 |
| 删掉凭据管理器里以 `51bd2a61c6073b98a2ee983d34158da7` 开头的几条（P4-3 的测试数据，自动模式不让程序删） | 随时，不删也没有影响 |
| 决定要不要删编辑器的旧版本记录 `.history`（18 MB，含旧的 `.env`，删了找不回来） | 随时 |
| 决定要不要代码签名证书（没有也能发布，但 Windows 会弹 SmartScreen 警告，macOS 要到系统设置里放行）。有了以后填 DESIGN.md 第 12 节列的 secret | 发布前 |
| 确认 GitHub 的 secret `OAUTH_CREDENTIALS_JSON` 和本机 `src-tauri/oauth2_credentials.json` 相同，不同就更新它，否则正式版里 Gmail 和 Outlook 要重新登录 | 发布前 |
| 提供一个能装软件的 Windows 测试环境（打开 Windows Sandbox、虚拟机或另一台电脑），实测 v1.0.2 更新到 v2 | 发布前 |
| 决定怎样对待现有的 v1 用户：v2 发布后他们会不经同意就更新，而且要重新添加账户 | 发布前 |

## 上一个 session 的交接

**接着做阶段 5**（后台运行怎么工作见 DESIGN.md 第 8 节）
- **不要在 `.dev-data/real` 或它的副本上启用主密码**：两者共用钥匙串条目，启用会删掉 `data-key`，另一份就打不开了（救法见 DESIGN.md 第 7 节“主密码”）。
- 锁定或数据打不开时 `Api` 不存在（打不开时 `Gate` 也不存在），要用它们的新代码都要 `try_state`。
- 发布前要改 CHANGELOG 和 `apps/desktop/RELEASE_NOTES.md`。发布的步骤、secret 和在本机测更新的办法见 DESIGN.md 第 12 节，切换用户数据的步骤见第 9 节。
- 正式版的产品名、程序文件名、发布者和 UpgradeCode 不能改，否则更新后会装出两份；应用标识也不能改，数据目录以它命名。
- 日志里页面出错的位置是压缩后的行列号，对应的 source map 在 release 的 `frontend-<系统>.tar.gz` 里。
- 数据目录里新加的文件会被 `copy-to-release` 复制，只属于进程的要加进 `transfer.rs` 的 `LEFT_OUT`。
- 发布流程里用到的脚本不要写成 Bash：Windows 上检出时换行符会变，Bash 就跑不了（`.gitattributes` 能解决，但自动模式不让创建）。
- `.dev-data/real` 已升级到迁移 0020，备份还是 0019。

**改代码时要注意**
- 草稿行的 `messages.body_state` 是 `downloaded` 但 `blob_key` 为空；凡是移动、删除邮件的新代码都要先问 `drafts::mobility`；改草稿的新代码要先看 `outbox::is_locked`。
- 触发器里的 `INSERT OR IGNORE` 会被外层的 upsert（`ON CONFLICT DO UPDATE`）改成报错。写 `folders`、`placements`、`messages` 时不要用 upsert。
- `Engine` 运行时不要对同一账户再调用 `Sync::run`，代码没有阻止。
- 迁移 0010 以后的都不清空数据，但旧程序打不开升级后的数据库。
- 改索引、列表或搜索的查询后要重跑基准（DESIGN.md 第 11 节），数据目录要给绝对路径；首次造数据约 5 分钟。
- 桌面版退出时会关闭数据库（`Api::close`），关闭后所有调用都返回 `Closed`；基准没有关。读操作之间没有空隙时日志也无法回收，界面不要不停地查询。
- 写日志：用户会把日志发给别人。错误类型的 `Display` 不能引用任何内容，`%error` 才能放心写；不要写 `?error`。新的 crate 要加进 `mail-log` 的 `SOURCES`。规则见 DESIGN.md 第 7 节“日志”。
- 装了 `replace_panic_hook` 的测试失败时看不到断言的内容，做法见 `tests/privacy.rs`。`imap-proto` 遇到 `[ALERT]中文` 这样的回应会 panic，账户任务会接住并重试，P1-11 要留意（日志里搜 `panicked`）。
- 没有 CONDSTORE 的服务器上（Outlook 和 GMX 都是），最近 500 封以外的标记变化最多 6 小时后才会反映。
- Cargo 会警告未使用的依赖，这类警告不受 `-D warnings` 影响，要自己留意输出。

**在构建版里测试（Windows）**
- 用 `npm run tauri build -- --debug` 构建，加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333 --disable-features=CalculateNativeWinOcclusion"` 启动（不关遮挡检测时截图会卡住），用 DevTools 协议检查页面和调用命令。连着跑几次时，给每次设不同的 `WEBVIEW2_USER_DATA_FOLDER` 和端口。主窗口的标题是 `Colimail v2 Dev`，语言存在 WebView 的数据目录里，换目录会变回系统语言。主窗口的地址是 `http://tauri.localhost/`，写信窗口是 `…/compose.html`，按前缀找会认错。
- 用户可能正在用电脑：用 `CreateDesktop` 建一个隐藏桌面，在 `STARTUPINFO.lpDesktop` 里指定它来启动程序（先让另一个进程一直留在那个桌面上，否则偶尔会一启动就退出），窗口就不会出现在屏幕上、也不抢焦点，DevTools 照常能用。那里没有任务栏，托盘图标点不了，菜单项可以给 `tray_icon_app` 窗口发 `WM_COMMAND`（没换过语言时，打开、写信、退出是 1000 到 1002，每换一次加 3；锁定时打开、退出是 1000 和 1001，解锁后打开是 1002）；菜单弹不出来，但枚举 `HMENU` 可以读到它的文字。
- Claude 桌面应用里启动的程序写 `HKCU` 只写进私有副本，通知和启动项要从终端面板启动程序来测。横幅可以用 UI Automation 点（`FlexibleToastView`），要等它停稳约 1.5 秒；全屏游戏时不弹。
- Dovecot 偶尔会漏报 IDLE：邮件恰好在它让连接休眠的那一刻到达时，要到下一封才通知。
- 断网用一个 TCP 代理转发到 Dovecot 来模拟，账户用 `mail-cli account add` 添加，要设 `COLIMAIL_TRUST`。Dovecot 容器不提供 SMTP；P4-4 和 P4-5 用一个临时的 Node 脚本收信并投进 Dovecot 的收件箱，证书用 `tests/dovecot/certs/server.pem`。
- 让窗口渲染出错：伪造 `query_accounts` 返回 `[null]`，写信窗口里再用 `action_rename_account` 触发刷新。
- 伪造命令的返回值用 `Fetch.enable` 拦截 `http://ipc.localhost/<命令名>`，只拦 POST，OPTIONS 要放行。关窗要给窗口发 `WM_CLOSE` 才会走页面的保存流程；页面自己调用命令关窗后，那个页面的 DevTools 请求不会再有回应，不要等。
- 拖文件用 `Input.dispatchDragEvent`，`data.files` 填真实路径，文件夹也行。系统的选文件窗口是属于本程序的 `#32770` 窗口：给里面 ID 为 1148 的输入框（另存时是 1001）发 `WM_SETTEXT`，再发 `WM_COMMAND` 1 确定。`cargo test` 可能把 `target/debug/colimail-desktop` 换成开发版，之后要重新构建。
- 查外连用 `--host-resolver-rules` 把域名指到自己的端口，加 `--log-net-log=<文件>` 查 DNS。`Log.enable` 会补发之前的日志，查 CSP 报错要先重新加载页面。鼠标事件的坐标是 CSS 像素（本机缩放 1.5）。
- 真实账户里留有测试邮件。2026-12-23 的都在“已删除”里：P4-4 的 Gmail 8 封，Outlook 7 封，GMX 8 封；P4-5 的每个账户 2 封（主题以“Colimail 附件测试”开头，每封约 10 MB）。2026-12-22 的：每个账户 `Colimail-Test` 里 3 封；“已删除”里 Gmail 2 封，Outlook 和 GMX 各 11 封；Gmail 还有 3 封只在“所有邮件”里。用真实数据测界面时要当心自动已读：不要选中邮件，直接调用命令。Outlook 偶尔在登录后回一次没有代码的拒绝，隔几秒重试即可。
- `mail-cli` 和桌面版每个新数据目录都会在钥匙串留下 `<profile-id>.data-key` 和各账户的条目，删目录时要用 `cmdkey /delete` 清理。

**环境**
- WSL 里装了 Ubuntu 24.04（`wsl -d Ubuntu-24.04 -u dev`），有 Rust、WebKitGTK、Xvfb、xdotool；编译时把 `CARGO_TARGET_DIR` 设为 `~/target-v2`。P2-4 测 Linux 界面的做法：先在 Windows 上 `npm run build`，再 `cargo build --features tauri/custom-protocol`；设 `TAURI_WEBVIEW_AUTOMATION=true`，由 `WebKitWebDriver` 启动程序，鼠标用 `xdotool`，外连用 `strace -f -e trace=connect` 看。缺的包用 `apt-get download` 加 `dpkg -x` 解压。在 `unshare -rm` 里要换掉 `/proc/version` 和 `/proc/sys/kernel/osrelease`，否则 `open` 会认出 WSL。
- CI（`.github/workflows/v2.yml`）跑三个系统和 `dovecot` 任务，有缓存时约 4 分钟。macOS 任务有时分不到机器，15 分钟后取消，重跑即可。极慢的机器上 `full_cache_keeps_the_newest…` 可能超时。
- 首次编译或升级 `cc` 等构建工具时要编译 OpenSSL，Windows 上约 8 分钟。Git Bash 里若读不到用户环境变量，要手动设置 `OPENSSL_SRC_PERL` 和 `PATH` 里的 NASM。
- 系统钥匙串测试要手动跑：`cargo test -p mail-store --lib -- --ignored`。`tests/sqlcipher.rs` 会打印几行 `ERROR CORE`，属正常。
- 强行结束 `npm run tauri dev` 可能留下 `colimail-desktop` 进程。
- Google Cloud 项目早已可用，不用再提醒用户审核。
