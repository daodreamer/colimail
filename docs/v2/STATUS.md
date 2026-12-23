# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-23
**当前阶段：** 阶段 4（写信），P4-1 到 P4-4 已完成。阶段 3 的任务已全部完成。阶段 2 只剩 P2-4 在 macOS 上的验证，阶段 1 只剩 P1-11
**下一个任务：** P4-5 附件（见 [PLAN.md](PLAN.md)，开始前先补上完成标准）。推送仍要每次先问用户。

## 现状

- 引擎（`crates/`）：账户和登录、首次和增量同步、IDLE、断线重试、正文下载和预下载、搜索、会话、离线操作队列（已读、星标、移动、删除、文件夹的新建改名删除、手动指定特殊文件夹）、草稿的保存和上传、回复和转发、发件箱（发送、结果未知的处理、已发送副本、给原信加标记）。各部分怎么工作见 DESIGN.md 第 3 到 6 节。
- 桌面版（`apps/desktop`）：三栏界面、统一收件箱、会话、搜索、读信、附件、多选、快捷键、添加和修改账户、写信窗口、草稿、回复和转发、发送和发件箱，中英文、三种主题（DESIGN.md 第 7、8 节）。`bundle.active` 为 `false`，暂不产出安装包。
- **还不能添加附件**。转发时带上的原附件能正常发送。
- 命令行 `mail-cli`：`account add / list / login / remove`、`sync`、`run`、`audit`（与服务器对账，只读）、`search`、`soak`、`seed`、`fill`。连测试服务器时加 `--trust tests/dovecot/certs/ca.pem`。
- 测试服务器：Docker 里的 Dovecot（`tests/dovecot/`）和进程内的假服务器（`crates/mail-test-server`），用法见 DESIGN.md 第 11 节和 CLAUDE.md。本机 Docker Desktop 不会自动启动，先运行 `docker desktop start`。
- 已知的缺口：没有撤销按钮；不能把邮件拖到文件夹上，也不能把文件夹移到别的文件夹下面；搜索结果不显示邮件在哪个文件夹，也不高亮命中的词；离开文件夹或搜索再回来时，列表回到顶部。
- Rust 由 `rust-toolchain.toml` 固定为 1.100.1，对 v1 的 `src-tauri/` 也生效。其余代码全部是 v1（`src/`、`src-tauri/`）。
- 本机编译 OpenSSL 用的 Strawberry Perl 和 NASM 在 `D:\Programs`，已设置用户环境变量 `OPENSSL_SRC_PERL` 和 `PATH`。

## 未完成的断点

- P1-11：长测命令 `mail-cli soak` 已完成，12 小时长测还没开始。**不要自行启动**，用户会在有时间时通知；届时先关闭桌面版，把 `.dev-data/soak/mail-cli.exe` 换成新构建的（现在的那份打不开迁移 0011 到 0018 之后的数据库），并问清是否用 `--feed` 往 `Colimail-Test` 写测试邮件。运行 `.dev-data/soak/mail-cli.exe`，不要直接运行 `target` 里的，否则会挡住编译。还要先加一个 Dovecot 测试账户。
- P2-4 的功能已完成，Windows 和 Linux 已验证，还差 macOS（要用户提供电脑）：用全部样本在真实界面上重跑，确认显示正常、没有脚本执行、打开和点击链接都不产生 TCP 连接。

## 未验证

怎么验证过的，看各任务提交时的本文件（`git log -p docs/v2/STATUS.md`）。下面只列还没验证的。

- **macOS 和 Linux**：界面在 macOS 上只验证了编译；Linux 上只在 WSL 的 Xvfb 里用软件渲染跑过 P2-4，没在真实桌面上测过显卡、Wayland 和输入法。P2-5 以后的界面都只在 Windows 上走过。P4-1 到 P4-4 的自动测试还没在 CI 上跑过，P3-6 以前的在三个系统上都通过了。
- **真实的中文输入法**：写信窗口、搜索框和快捷键都只用 DevTools 模拟过组字。
- **读屏软件**全部没测。
- **长时间运行和网络**（P1-11 时补）：真实的休眠唤醒、拔网线；`async-imap` 在真实服务器上长时间运行；真实账户断网时的改动、限流。
- **大邮箱**：50 万封只测了数据库部分，没测连着服务器的整体耗时，也没测机械硬盘和低配电脑；一次标记或移动几十万封、几千封的超长会话、超过 1.5 GB 的邮箱没测。加了草稿的查询后没有重跑基准。
- **读信**：真实邮件的显示效果没有逐封看过；系统代理下加载远程图片、macOS 的 `quarantine` 标记没测。焦点在邮件正文里时快捷键和 F6 不起作用（D-13 的代价），只能用 Tab 或鼠标。
- **账户**：内置表里各家的服务器地址没有连过；浏览器重新登录只用模拟服务器测过；没有用关掉 IMAP 的真实 Outlook 账户走过提醒；邮件地址和登录名不同的 Microsoft 账户没测；系统钥匙串在 macOS 上没测。
- **邮件操作**：服务器接受 STORE 却不保存某个标记时，本地会一直显示已改；没有 COPYUID 而且副本过一会儿才出现时，邮件会短暂消失。Gmail 里加星标后，最多 10 分钟才出现在“已加星标”里。选中的邮件被别的程序删掉后仍留在选择里。真实收件箱里的归档没测。
- **文件夹**：两个文件夹互换名字时认不出来；没认出改名时，从旧文件夹移出或删除它的改动会消失，没有提示；新建文件夹的回答丢失、又马上被别人改名时，会多出一个空文件夹。Outlook 和 GMX 上连着时改名、几十万封的文件夹、别的分隔符没测。
- **P4-1**：从真正的 Word 里复制（用的是照 Word 格式写的 HTML）。
- **P4-2**：Thunderbird 等真实程序写的草稿（用的是自己拼的邮件）；真实账户断网时写草稿、换账户、没有草稿文件夹；接近 18 MB 图片的草稿在慢网络上传要多久（上传期间这个账户的同步要等它）；没有 MOVE 的服务器上，替换别的程序写的草稿时 COPY 的回答恰好丢失，“已删除”里会多一份原件。关机时系统直接结束程序，最多丢最后一秒，没有实际关机试过。
- **P4-3**：引用在 Gmail 网页版、Outlook、Apple Mail 等程序里的实际样子（只在自己的阅读区看过生成的邮件）；真实新闻邮件的引用；几 MB 的 HTML 原文；PGP 和 S/MIME 邮件的转发（签名会成为附件）。没有写尺寸的跟踪像素认不出来，会留在引用里。整页都用绝对定位排版的原文，引用里可能被裁掉。
- **P4-4**：发出的邮件在 Gmail 网页版、Outlook、Apple Mail 里的样子（只在自己的阅读区看过）；别的服务商会不会自己保存副本、要多久（超过 10 秒会出现两份）；真实服务器的限额和 greylisting、真实的发信登录被拒（用假服务器测过）；几十 MB 的邮件在慢网络上发送；关机时正在发送；macOS 上的 Cmd+Q。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 真实的 Linux 桌面（虚拟机或实体机），确认输入法和显卡相关问题 | P2-4 |
| 有时间时通知开始长测：关闭桌面版，电脑连续运行 12 小时，期间断网和休眠几次 | P1-11 |
| 用真实的中文输入法在写信窗口里试一遍（正文、链接和图片旁边、地址栏、主题栏） | 阶段 4 结束前 |
| 删掉凭据管理器里以 `51bd2a61c6073b98a2ee983d34158da7` 开头的几条（P4-3 的测试数据，自动模式不让程序删） | 随时，不删也没有影响 |
| Windows 和 macOS 的代码签名证书 | P5-6 |

## 上一个 session 的交接

**接着做阶段 4**
- P4-5：附件存进 `draft_files`（`kind = 'attachment'`），上传、MIME、读回、换账户、清理都已支持，还差添加的命令、大小限制和界面。删除已经有了：ID 随保存放进 `DraftContent.removed_files`，界面在 `Compose.tsx` 的 `Attachments`。附件现在只来自打开窗口时的 `draft.attachments`，添加时要另记一份。转发时复制的附件和引用里的图片（`quoted_picture`）也要算进总大小，前端的 18 MB 上限只算正文里的图片。发送走 `Api::send_composition`，附件不用另外处理；服务器嫌太大时回 552，算永久失败，用户能修改。EHLO 里的 SIZE 还没有读，要在发送前检查大小时，从 `mail_proto::smtp` 的 `SmtpSession` 里取。“缺少附件”的提醒加在 `Compose.tsx` 的 `send` 里，和“没有主题”的提问放在一起，正文用 `content.html`，不要算引用的原文。
- 退出程序时会等发件箱（`quit.rs`，D-57），但不等草稿传完，下次启动再传。P5-1 做托盘和退出流程时一起改。桌面版还能同时开两个，发送有文件锁，其他的没有。

**改代码时要注意**
- 草稿行的 `messages.body_state` 是 `downloaded` 但 `blob_key` 为空；凡是移动、删除邮件的新代码都要先问 `drafts::mobility`；改草稿的新代码要先看 `outbox::is_locked`。
- 触发器里的 `INSERT OR IGNORE` 会被外层的 upsert（`ON CONFLICT DO UPDATE`）改成报错。写 `folders`、`placements`、`messages` 时不要用 upsert。
- `Engine` 运行时不要对同一账户再调用 `Sync::run`，代码没有阻止。
- 迁移 0010 以后的都不清空数据，但旧程序打不开升级后的数据库。
- 改索引、列表或搜索的查询后要重跑基准（DESIGN.md 第 11 节），数据目录要给绝对路径；首次造数据约 5 分钟。
- 桌面版和基准退出时都没有关闭数据库（`Store::close`），日志文件会留到下次打开才回收，P5-1 时要关闭它。读操作之间没有空隙时日志也无法回收，界面不要不停地查询。
- 界面没有错误边界，渲染或 effect 里抛出异常时整个窗口变成空白，P5-3 时加。`imap-proto` 的 panic 信息可能引用服务器的原文，P5-3 时要替换掉默认的 panic 处理。它遇到 `[ALERT]中文` 这样的回应会 panic，账户任务会接住并重试，P1-11 要留意。
- 没有 CONDSTORE 的服务器上（Outlook 和 GMX 都是），最近 500 封以外的标记变化最多 6 小时后才会反映。
- Cargo 会警告未使用的依赖，这类警告不受 `-D warnings` 影响，要自己留意输出。

**在构建版里测试（Windows）**
- 用 `npm run tauri build -- --debug` 构建，加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333 --disable-features=CalculateNativeWinOcclusion"` 启动（不关遮挡检测时截图会卡住），用 DevTools 协议检查页面和调用命令。连着跑几次时，给每次设不同的 `WEBVIEW2_USER_DATA_FOLDER` 和端口。主窗口的标题是 `Colimail v2 Dev`，语言存在 WebView 的数据目录里，换目录会变回系统语言。主窗口的地址是 `http://tauri.localhost/`，写信窗口是 `…/compose.html`，按前缀找会认错。
- 断网用一个 TCP 代理转发到 Dovecot 来模拟，账户用 `mail-cli account add` 添加，要设 `COLIMAIL_TRUST`。Dovecot 容器不提供 SMTP；P4-4 用一个临时的 Node 脚本收信并投进 Dovecot 的收件箱，证书用 `tests/dovecot/certs/server.pem`。
- 伪造命令的返回值用 `Fetch.enable` 拦截 `http://ipc.localhost/<命令名>`，只拦 POST，OPTIONS 要放行。关窗要给窗口发 `WM_CLOSE` 才会走页面的保存流程；页面自己调用命令关窗后，那个页面的 DevTools 请求不会再有回应，不要等。
- 查外连用 `--host-resolver-rules` 把域名指到自己的端口，加 `--log-net-log=<文件>` 查 DNS。`Log.enable` 会补发之前的日志，查 CSP 报错要先重新加载页面。鼠标事件的坐标是 CSS 像素（本机缩放 1.5）。
- 真实账户里留有测试邮件。2026-12-23（P4-4）的都在“已删除”里：Gmail 8 封，Outlook 7 封，GMX 8 封。2026-12-22 的：每个账户 `Colimail-Test` 里 3 封；“已删除”里 Gmail 2 封，Outlook 和 GMX 各 11 封；Gmail 还有 3 封只在“所有邮件”里。用真实数据测界面时要当心自动已读：不要选中邮件，直接调用命令。Outlook 偶尔在登录后回一次没有代码的拒绝，隔几秒重试即可。
- `mail-cli` 和桌面版每个新数据目录都会在钥匙串留下 `<profile-id>.data-key` 和各账户的条目，删目录时要用 `cmdkey /delete` 清理。

**环境**
- WSL 里装了 Ubuntu 24.04（`wsl -d Ubuntu-24.04 -u dev`），有 Rust、WebKitGTK、Xvfb、xdotool；编译时把 `CARGO_TARGET_DIR` 设为 `~/target-v2`。P2-4 测 Linux 界面的做法：先在 Windows 上 `npm run build`，再 `cargo build --features tauri/custom-protocol`；设 `TAURI_WEBVIEW_AUTOMATION=true`，由 `WebKitWebDriver` 启动程序，鼠标用 `xdotool`，外连用 `strace -f -e trace=connect` 看。缺的包用 `apt-get download` 加 `dpkg -x` 解压。在 `unshare -rm` 里要换掉 `/proc/version` 和 `/proc/sys/kernel/osrelease`，否则 `open` 会认出 WSL。
- CI（`.github/workflows/v2.yml`）跑三个系统和 `dovecot` 任务，有缓存时约 4 分钟。macOS 任务有时分不到机器，15 分钟后取消，重跑即可。极慢的机器上 `full_cache_keeps_the_newest…` 可能超时。
- 首次编译或升级 `cc` 等构建工具时要编译 OpenSSL，Windows 上约 8 分钟。Git Bash 里若读不到用户环境变量，要手动设置 `OPENSSL_SRC_PERL` 和 `PATH` 里的 NASM。
- 系统钥匙串测试要手动跑：`cargo test -p mail-store --lib -- --ignored`。`tests/sqlcipher.rs` 会打印几行 `ERROR CORE`，属正常。
- 运行 v1 的 Tauri 命令行会改写 `src-tauri/Cargo.toml` 的换行符，用 `git checkout` 还原。强行结束 `npm run tauri dev` 可能留下 `colimail-desktop` 进程。
- Google Cloud 项目早已可用，不用再提醒用户审核。
