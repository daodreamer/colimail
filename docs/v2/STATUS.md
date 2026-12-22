# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-23
**当前阶段：** 阶段 4（写信），P4-1 已完成。阶段 3 的任务已全部完成。阶段 2 只剩 P2-4 在 macOS 上的验证，阶段 1 只剩 P1-11
**下一个任务：** P4-2 草稿（见 [PLAN.md](PLAN.md)，开始前先补上完成标准），或先补 P2-4 在 macOS 上的验证（见断点）。推送仍要每次先问用户。

## 现状

- 测试服务器已就绪：Docker 里的 Dovecot（`tests/dovecot/`）和进程内的假服务器（`crates/mail-test-server`），用法见 DESIGN.md 第 11 节和 CLAUDE.md。本机 Docker Desktop 不会自动启动，先运行 `docker desktop start`。
- Rust 由 `rust-toolchain.toml` 固定为 1.100.1，对 v1 的 `src-tauri/` 也生效。本机默认的 stable 仍是 1.90，未改动。
- `mail-store` 有了 `SecretStore`（系统钥匙串和内存两种实现）、加密数据库、迁移、单写多读（`Store::read` / `write`）和完整表结构。`accounts`、`folders`、`messages` 和 `placements` 有读写函数，其他表由用到它们的任务添加。
- `mail-proto` 有 OAuth 登录和刷新，以及 IMAP 连接层（登录、列文件夹、选择、拉取、查 UID）；`mail-engine` 的 `Accounts` 管理账户和凭据，`credentials()` 返回可直接登录的密码或令牌；`mail-cli` 有 `account add / list / login / remove`，以及往本地文件夹写假邮件的 `fill`（试大邮箱用，DESIGN.md 第 11 节）。`mail-render` 能解析邮件头、正文和附件，并清洗 HTML（DESIGN.md 第 7 节）。
- `mail-engine` 的 `Sync::run` 同步一个账户：更新文件夹、拉新邮件、应用标记变化和删除、补历史、清理孤立邮件，可以随时中断。命令行是 `mail-cli sync <账户 ID>`，连测试服务器时加 `--trust tests/dovecot/certs/ca.pem`。
- `mail-engine` 的 `Engine` 让所有账户保持同步：IDLE、轮询、断线重试、休眠后重连（DESIGN.md 第 4.5 节）。命令行是 `mail-cli run`，按 Ctrl+C 结束，会打印每个账户的状态变化。桌面版也用它。
- `Engine::download` 下载用户打开的邮件，其余的由引擎在后台从新到旧预下载，最多 1.5 GB（P2-10，D-30）；`Bodies` 读取正文和附件（DESIGN.md 第 4.6 节）。命令行还没有查看正文的命令。
- 操作队列已可用（P3-1，DESIGN.md 第 5 节，D-31）：`Engine::set_flag` 改已读或星标，断网时先存着，联网后按顺序发出。`Sync::run` 也会先发出等待中的改动，所以 `mail-cli sync` 和 `run` 不再是只读的。
- 可以移动、归档、删除邮件（P3-3，DESIGN.md 第 5 节和第 8 节，D-33、D-34）。没有撤销按钮，误删的要自己从“已删除”移回来；不能拖到文件夹上。
- 可以新建、改名、删除文件夹（P3-4，DESIGN.md 第 5 节和第 8 节，D-35、D-36）：删除时邮件移到“已删除”。不能把文件夹移到别的文件夹下面，特殊文件夹（包括按名字猜出来的归档等）不能改名和删除。
- 别的程序给文件夹改名或移动后，本地仍是同一个文件夹，等待中的改动照常发出（P3-5，DESIGN.md 第 4.3 节和第 5 节，D-37）。
- 账户设置里可以选哪个文件夹用作归档、已删除等（P3-6，DESIGN.md 第 5 节和第 8 节，D-38），只在本机有效。Gmail 不能选。选作特殊用途的文件夹不能改名和删除，要先改回“自动”。
- `mail-store` 的 `search` 搜索标题、地址、正文和附件名（DESIGN.md 第 6 节），命令行是 `mail-cli search <内容>`。
- 界面里可以添加账户（P2-5，DESIGN.md 第 8 节）：按地址识别服务商，密码账户先测收信和发信登录再保存，Gmail 和 Outlook 只走浏览器。`mail-cli account add` 仍然不检查密码，第一次同步时才发现。账户旁的齿轮打开设置，可以重新登录、改密码和服务器、删除账户（P2-8，D-28）。Outlook 账户授权成功但被 IMAP 服务器拒绝时，会提醒检查 IMAP 开关（P2-9，DESIGN.md 第 7 节）。
- `apps/desktop` 已接入引擎（DESIGN.md 第 8 节）：启动时打开数据库并开始同步，命令有账户、文件夹、邮件列表、搜索、打开邮件和立即同步，变化通过 `mail` 事件推给前端。`bundle.active` 为 `false`，暂不产出安装包。
- 界面是三栏（DESIGN.md 第 8 节“界面结构”）：账户和文件夹树、邮件列表、阅读区，可调宽度，有浅色、深色、跟随系统三种主题，中英文（D-19），快捷键 ? F6 J K N P U S E M C Del F9 Ctrl+F Ctrl+N。用 Tailwind 4 和 shadcn/ui 的写法（D-20）。列表是定高虚拟列表，按位置分页（D-21、D-22），能多选，同步时选择和视图位置不变（DESIGN.md 第 8 节）。阅读区能显示清洗后的 HTML 或纯文本，远程图片按封放行，附件能打开和保存，链接先确认再打开（DESIGN.md 第 7 节）。正文显示满 1 秒后标为已读，已读和星标可以用按钮、快捷键和多选修改（P3-2，D-32）。
- 有两个以上账户时默认打开统一收件箱；列表上方的搜索框可以搜所有账户或其中一个（P2-6，DESIGN.md 第 8 节，D-27）。搜索结果不显示邮件在哪个文件夹，也不高亮命中的词；离开文件夹或搜索再回来时，列表回到顶部。
- 默认按会话显示，左下角可以关掉（P2-7，DESIGN.md 第 3 节和第 8 节，D-29）。按会话显示时选中的是会话 ID，操作时由 `threads::to_change` 或 `threads::in_folders` 换成当前文件夹里的邮件（D-32）。
- 可以写信（P4-1，DESIGN.md 第 7 节和第 8 节“写信窗口”，D-39 到 D-41）：每封信一个独立窗口，有收件人、主题、TipTap 正文、粘贴清洗和内嵌图片。**还不能保存和发送**，关窗前会问，窗口顶部也写明了；结束进程或关机时没写完的信会丢。快捷键 C 和 Ctrl+N。
- 其余代码全部是 v1（`src/`、`src-tauri/`）。
- 本机编译 OpenSSL 用的 Strawberry Perl 5.42.3.2 和 NASM 3.02 在 `D:\Programs`，已设置用户环境变量 `OPENSSL_SRC_PERL` 和 `PATH`。设置之前就已打开的程序要重启才能读到。

## 未完成的断点

- P1-11：长测命令 `mail-cli soak` 已完成，12 小时长测还没开始。**不要自行启动**，用户会在有时间时通知；届时先关闭桌面版，把 `.dev-data/soak/mail-cli.exe` 换成新构建的（现在的那份打不开迁移 0011 到 0014 之后的数据库），并问清是否用 `--feed` 往 `Colimail-Test` 写测试邮件。运行 `.dev-data/soak/mail-cli.exe`，不要直接运行 `target` 里的，否则会挡住编译。还要先加一个 Dovecot 测试账户。2026-12-21 三个真实账户都用 `mail-cli audit` 对过账，与服务器完全一致：Gmail 40 封，Outlook 13 封，GMX 8678 封（最大的文件夹 5189 封，不用再造邮件）。Outlook 和 GMX 都没有 CONDSTORE。
- P2-4 的功能已完成，Windows 和 Linux 已验证，还差 macOS（要用户提供电脑）：用全部样本在真实界面上重跑，确认显示正常、没有脚本执行、打开和点击链接都不产生 TCP 连接。

## 未验证

- 桌面外壳在 macOS 上只验证了编译，没有实际开过窗口。Linux 上只在 WSL 的 Xvfb 里用软件渲染跑过（P2-4），没在真实桌面上测过显卡、Wayland 和输入法。
- HTML 邮件显示方案（D-13）在 macOS 上的表现，以及在真实 Linux 桌面上的表现（只在 WSL 的虚拟屏幕里测过）。P2-4 时补测。
- P2-4 没测：真实邮件的显示效果、系统代理下加载远程图片、macOS 的 `quarantine` 标记。焦点在邮件正文里时快捷键不起作用（正文不能运行脚本，D-13 的代价），F6 也出不来，只能用 Tab 或鼠标。
- `async-imap` 在真实服务器上长时间运行的表现（P1-11）。首次同步已在三家真实服务器上对过账，增量同步只在 Dovecot 和假服务器上专门测过；大邮箱里只测了数据库部分（都在 30 ms 内），没测连着服务器的整体耗时。
- 真实的休眠唤醒没有测，只测了时间跳变的判断和重连本身。断网和半开连接用假服务器模拟，另外实际重启过 Dovecot；没有拔过网线。P1-11 长测时补。
- P1-9 和 P1-10 已在 CI 的三个系统上通过（Windows 那次失败是测试竞态，见交接）；P2-1 到 P2-3 只在 Windows 上测过。P2-3 的 50 万封实测（DESIGN.md 第 11 节）用的是 debug 构建，没测低配电脑；选中的邮件被别的程序删掉后仍留在选择里（在这里删的会移到下一行）。P2-2 在 Windows 构建版上连 Dovecot 实测过：文件夹树（含中文名和子文件夹）、未读数、打开邮件后下载并显示、快捷键、切换语言和主题、拖动分隔条、重新加载后设置保留，且 DevTools 里没有 CSP 报错。没有用真实的中文输入法试过快捷键。基准只在一台快的 Windows 电脑上跑过，没测机械硬盘、低配电脑和刚开机时的速度。
- 正文解析在 8729 封真实邮件上没有报错（P2-10），但显示内容是否正确没有逐封看过。
- 系统钥匙串只在 Windows 上实测了读写。Linux 上用 gnome-keyring 走通过添加账户和启动（P2-4），没有 Secret Service 时返回 `SecretError::Unavailable`；macOS 上的读写也没测，CI 只跑了不碰钥匙串的测试。
- P2-5 在 Windows 构建版上连 Dovecot 和临时的 SMTP 服务器走通过：密码错误、发信服务器连不上、填 Gmail 服务器时转到浏览器登录、成功添加并同步、重复添加，没有 CSP 报错。没测：登录后窗口回到前面、内置表里各家的服务器地址（取自 v1 和公开资料，没有连过）、macOS 和 Linux。
- P2-6 在 Windows 构建版上用两个 Dovecot 账户（各 150 封）走通过，没有 CSP 报错；50 万封只测了数据库部分，没在界面上滚动合并的列表。输入法组字用 DevTools 模拟，没用真实输入法。没测 macOS 和 Linux。
- P2-8 在 Windows 构建版上连 Dovecot 走通过：密码错误后改对并继续同步、跳过发信测试、改名字、换服务器要求重输密码、删除账户后数据库、文件和钥匙串都清空，没有 CSP 报错。没测：浏览器重新登录在真实界面里的表现（引擎用模拟服务器测过）、删除有大量已下载正文的账户要多久、macOS 和 Linux。
- P2-9 在 Windows 构建版上看过侧栏、账户设置和添加账户后的提醒（中英文，没有 CSP 报错），账户状态是直接写进数据库的，添加时的浏览器登录用 DevTools 拦截代替。引擎区分两种情况用假服务器测过。没有用关掉 IMAP 的真实 Outlook 账户走过；单位的 Microsoft 365 邮箱里这个开关可能在别处，也没有核对。没测 macOS 和 Linux。
- P2-7 在 Windows 构建版上连 Dovecot 走通过：跨文件夹归组、40 封的长会话、读信时来新邮件、已删除里的邮件、切换显示方式，没有 CSP 报错。没有用真实邮箱的邮件试过归组效果；几千封的超长会话没测；没测 macOS 和 Linux。
- P2-10 在 Windows 构建版上连 Dovecot 走通过：1200 封约 75 秒下完，期间滚动列表帧时间 p95 6.4 ms；停掉服务器后（包括断网时重启程序），没打开过的邮件能读、能搜到正文，没有 CSP 报错。2026-12-22 用户同意后又用三个真实账户跑过：8729 封全部下完（865 MB，约 27 分钟，GMX 每秒约 5.5 封），没有失败或限流；下载期间打开没下载的旧邮件要 0.3 到 0.4 秒。没测：Gmail 和 Outlook 的大邮箱（这两个账户只有 22 和 13 封，看不出限流）、超过 1.5 GB 的邮箱、macOS 和 Linux 的界面。没有开关，也不识别按流量计费的网络。
- P3-1 只在 Windows 上用假服务器和 Dovecot（有和没有 CONDSTORE 两种）测过，包括发送途中反复结束进程。2026-12-22 用户同意后，又在 Windows 构建版里用真实的 Gmail、Outlook 和 GMX 各改了 6 封测试邮件的已读和星标（只在 `Colimail-Test` 里），再同步后不变，点完立即结束程序再启动也会补发，`audit` 与服务器完全一致。Gmail 改一次，“所有邮件”里同时变化。没测：真实账户断网时的改动、一次改很多封会不会限流、服务器拒绝。服务器接受 STORE 却不保存某个标记（PERMANENTFLAGS 里没有）的情况没有处理：本地会显示已改，有 CONDSTORE 的服务器上之后的同步也不会纠正。
- Gmail 里加星标后，邮件要等下一遍检查全部文件夹（最多 10 分钟）才出现在“已加星标”文件夹里。
- P3-2 在 Windows 构建版上连 Dovecot 走通过：自动已读、快速翻过不算、按钮、快捷键、列表里的星标、跨文件夹会话、Ctrl+A 后标记、别的程序改动、断网时标记后重启再恢复，没有 CSP 报错。失败提示用 DevTools 伪造的返回值看过样子，引擎部分用假服务器测过。没测：几十万封一起标记要多久（存储层 debug 构建约每 1000 封 17 ms）、读屏软件、macOS 和 Linux。
- P3-3 只在 Windows 上测过：存储层有随机模型，引擎用假服务器试过三种能力组合下每条命令回答丢失的情况，两种 Dovecot 上反复结束进程，构建版里走通过按键、按钮、选文件夹、会话、彻底删除、断网重启，没有 CSP 报错。2026-12-22 用户同意后，用真实的 Gmail、Outlook 和 GMX 各 6 封测试邮件走通过归档、删除、从“已删除”移回、彻底删除、点完立即结束程序再启动，`audit` 与服务器完全一致，没有未发的改动。Gmail 的标签行为与 DESIGN.md 第 5 节一致：移到“所有邮件”会去掉原标签，删除会离开全部标签，移回后重新出现在“所有邮件”里。GMX 没有归档文件夹，要先在账户设置里选一个（P3-6）。没有单独核对各家是否返回 COPYUID。没测：真实收件箱里的归档（只从 `Colimail-Test` 移到“所有邮件”，命令相同）、没有 COPYUID 而且副本过一会儿才出现的服务器（邮件会短暂消失，下一遍同步时回来）、一次移动几十万封（debug 构建约每 1000 封 0.26 秒）、macOS 上的删除键、读屏软件。50 万封的基准没有重跑，保存 500 封的耗时在小库上没有变化。
- P3-4 在 Windows 上测过：存储层有随机模型，引擎用假服务器试过三种能力组合下每条命令回答丢失的情况，两种 Dovecot 上反复结束进程，构建版里走通过新建、改名、删除、断网时连着改、结束进程后重启再恢复、服务器拒绝的提示、右键菜单和深色主题，`audit` 一致，没有 CSP 报错。2026-12-22 用户同意后，又在 Windows 构建版里用真实的 Gmail、Outlook 和 GMX 走通过（只在 `Colimail-Test` 下面，直接调用界面的命令，没有点界面）：新建子文件夹并移入邮件、给已有邮件和子文件夹的文件夹改名（三家都会连子文件夹一起改，本地不用重新拉取）、中文和带引号反斜杠的名字、连着改动和删除时立即结束程序再启动，`audit` 都没有差异。删除后 Outlook 和 GMX 的邮件在“已删除”里，Gmail 的留在“所有邮件”里，都不多不少。400 字的名字 Gmail 和 Outlook 拒绝，会恢复并提示；GMX 接受。没测：真实账户长时间断网后的改动、Gmail 保留的名字、几十万封的文件夹要多久、用别的分隔符或没有层级的服务器、菜单键、读屏软件、macOS 和 Linux 的界面。
- P3-5 只在 Windows 上测过：存储层有随机模型，引擎用假服务器试过三种能力组合下断网时、连着时、回答丢失时被别人改名，两种 Dovecot 上由另一个客户端改名和移动。没有改界面，也没有在构建版里走过。2026-12-22 用户同意后，用真实的 Gmail、Outlook 和 GMX 测过断网时另一条 IMAP 连接改名、旧名字又被占用：三家的 UIDVALIDITY 都不变，改动都到位，`audit` 没有差异。连着时改名只在 Gmail 上测过，改动到位，但多出一个空标签 `colimail-test-p35-old`（在 `Colimail-Test` 外面，用户同意后已删除）；修复后（移动前列表不能早于 10 秒）只用假服务器测过。GMX 的多数文件夹共用 UIDVALIDITY，所以那里改名的空文件夹认不出来。在三家的网页上改名也测过，UIDVALIDITY 都不变，改动都到位，测试文件夹已清理。没测：Outlook 和 GMX 上连着时改名。已知的限制：两个文件夹互换名字时认不出来；没认出来时，从旧文件夹移出或删除它的改动会消失，没有提示；新建文件夹的回答丢失、又马上被别人改名时，会多出一个空文件夹。
- P3-6 在 Windows 构建版上连 Dovecot 走通过：没有归档时的提示、选归档和已删除后马上使用、断网时更改、重启后保留、中英文，`audit` 一致，没有 CSP 报错。没测：真实账户（GMX 还没有选过归档）、Gmail 设置里的说明只在前端测试里看过、macOS 和 Linux。侧栏里特殊文件夹显示用途的名字，所以换掉的旧文件夹（如 `Trash`）在英文界面里会和新的重名，只能靠图标区分。
- P4-1 在 Windows 构建版上用 DevTools 走通过全部完成标准，没有 CSP 报错，网络日志里没有因粘贴产生的 DNS 查询和连接。没测：**真实的中文输入法**（只用 `Input.imeSetComposition` 模拟过，要用户用微软拼音等试一下正文、地址栏和主题栏）、从真正的 Word 里复制（用的是照 Word 格式写的 HTML）、读屏软件、macOS 和 Linux（尤其是输入法、拖放图片和 `draft:` 协议）。P4-1 的自动测试还没在 CI 上跑过。
- P3-1 到 P3-6 的自动测试已在 CI 的三个系统上通过（2026-12-22）。GitHub 有时分配不到 macOS 机器，15 分钟后取消，那不是测试失败，重跑那个任务即可。极慢的机器上 `full_cache_keeps_the_newest…` 可能因超时重新下载而失败。
- 真实的 Google 和 Microsoft 登录已走通（P1-13），令牌刷新也已在真实账户上验证（2026-12-22）。邮件地址和登录名不同的 Microsoft 账户没有测过。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 真实的 Linux 桌面（虚拟机或实体机），确认输入法和显卡相关问题 | P2-4 |
| 有时间时通知开始长测：关闭桌面版，电脑连续运行 12 小时，期间断网和休眠几次 | P1-11 |
| 用真实的中文输入法在写信窗口里试一遍（正文、链接和图片旁边、地址栏、主题栏） | 阶段 4 结束前 |
| Windows 和 macOS 的代码签名证书 | P5-6 |

## 上一个 session 的交接

- P4-2 接着做时：图片在引擎的 `compose.rs` 里，只在内存中，改成加密文件（`Blobs`）加一张表，ID 不变，草稿的 `body_html` 直接存 `editor.getHTML()`；窗口标签里的编号现在是进程内的计数，要换成或对应到草稿 ID；重新打开草稿时要把已有图片的 ID 和大小填进 `use-body.ts` 的 `sizes`，否则粘贴自己复制的图片会被当成外来的；Tauri 拦不住结束进程，`compose-close` 的询问和 `compose.interim` 的提示要一起改掉。
- P4-3 引用原文时，不要把整封 HTML 放进编辑器，它只认识 `extensions.ts` 里的内容，其他都会丢。P4-4 发送前要处理正文 HTML：段落的外边距和空段落（`<p></p>` 在别的程序里没有高度）、表格边框都要写成行内样式；中文域名转 punycode；仍有无效地址时不能发。
- 构建版里用 DevTools 测两个窗口时，主窗口的地址是 `http://tauri.localhost/`，写信窗口是 `…/compose.html`，按前缀找会认错；窗口被挡住时截图会卡住，启动参数加 `--disable-features=CalculateNativeWinOcclusion`。
- 没有 CONDSTORE 的服务器上，最近 500 封以外的标记变化最多 6 小时后才会反映（`sync.rs` 的 `RECONCILE_INTERVAL`）。
- 真实账户里留有 2026-12-22 的测试邮件：每个账户 `Colimail-Test` 里 3 封；“已删除”里 Gmail 2 封，Outlook 和 GMX 各 11 封；Gmail 还有 3 封只在“所有邮件”里。用真实数据测界面时要当心自动已读，移动或删除后还会自动打开下一封：在页面加载前注入脚本，让 1000 毫秒的 `setTimeout` 不执行，并先用测试邮件确认；每次按键前核对只选中了那一封测试邮件。三个账户时侧栏放不下，点文件夹前要先滚动到它。
- 触发器里的 `INSERT OR IGNORE` 会被外层的 upsert（`ON CONFLICT DO UPDATE`）改成报错，记录变化的触发器因此失败过（P3-4）。写 `folders`、`placements`、`messages` 时不要用 upsert。
- `Engine` 运行时不要对同一账户再调用 `Sync::run`，代码没有阻止。
- 迁移 0005、0006 和 0009 会清空本地邮件并重置同步游标，旧的开发数据库打开后会重新同步。账户和凭据不受影响。迁移 0010 到 0013（操作队列、移动、文件夹）不清空，但旧程序打不开升级后的数据库。迁移 0008 给 `folders` 加了由触发器维护的 `message_count`，直接改 `placements` 的代码不用管它。
- 列表和搜索的查询已在 50 万封下达标（DESIGN.md 第 11 节）。改索引或这两个查询后要重跑基准，数据目录要给绝对路径（相对路径落在 `crates/mail-store/` 下）。首次造数据在本机空闲时约 5 分钟，同时编译别的东西会拖到半小时。
- 桌面版和基准退出时都没有关闭数据库（`Store::close`），日志文件会留到下次打开才回收，基准里见过 2 GB。P5-1 做退出流程时要关闭它。
- 读操作一个接一个、中间没有空隙时，数据库日志（WAL）无法回收，基准里涨到过 600 MB。停下来后会缩回 16 MB 以内。界面不要不停地查询。
- 桌面版用 `npm run tauri build -- --debug` 构建后，可以加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` 启动，用 DevTools 协议检查页面和调用命令。P2-1 到 P2-4 就是这样在 Windows 上连 Dovecot 实测的。验证邮件有没有外连时，再加 `--host-resolver-rules="MAP remote.example 127.0.0.1:<端口>"` 把样本里的域名指到自己的监听端口，加 `--log-net-log=<文件>` 查 DNS；最后用 DevTools 往邮件里强行放一个 `preconnect`，确认监听端口确实能记到连接。页面脚本较长时写进文件再用 `Runtime.evaluate` 执行，免得引号出错；帧时间用页面里的 `requestAnimationFrame` 记录，内存先 `HeapProfiler.collectGarbage` 再读 `Performance.getMetrics` 的 `JSHeapUsedSize`。命令的返回值可以用 `Fetch.enable` 拦截 `http://ipc.localhost/<命令名>` 来伪造，`invoke` 本身不能替换。用协议发鼠标事件时坐标是 CSS 像素（本机缩放 1.5）；`Log.enable` 会补发之前的日志，查 CSP 报错要先重新加载页面。连着跑几次时，给每次设不同的 `WEBVIEW2_USER_DATA_FOLDER` 和调试端口，否则上一个 WebView 没退完会启动失败。断网可以用一个 TCP 代理转发到 Dovecot 来模拟（证书对 127.0.0.1 的任何端口都有效），账户直接用 `mail-cli account add` 添加。设了模拟窗口大小时，截图会丢掉鼠标悬停状态。Dovecot 容器不提供 SMTP，测添加账户要自己开一个，证书用 `tests/dovecot/certs/`。测试邮箱可以用 Python 的 `imaplib` 往 Dovecot 里 APPEND，中文文件夹名要先转成 modified UTF-7。
- 2026-12-22 用户同意后，已推送到远端（到 `7b742d5`，P3-3 及其真实账户测试记录）。CI 的三个系统和 Dovecot 任务一次通过，所以 P2-10 和 P3-1 到 P3-3 的自动测试在 macOS 和 Linux 上也通过了，但界面在这两个系统上没有实际操作过。macOS 任务有时会因 GitHub 没有空闲机器被取消，重跑即可，不是代码问题。
- 界面没有错误边界：渲染或 effect 里抛出异常时整个窗口变成空白（P2-7 开发时遇到过一次，已修）。P5-3 做日志时要加上错误边界并记录。Vitest 的 happy-dom 和真实 WebView 有差别，界面改动要在构建版里走一遍。
- 下载连接如果闲置不到 1 分钟就悄悄失效（例如刚断网），下一次下载要等 60 秒超时后才会换新连接。
- `imap-proto` 的 panic 信息会由 Rust 默认的 panic 处理打印到 stderr，里面可能引用服务器的原文。桌面版做日志（P5-3）时要替换掉默认处理。
- `imap-proto` 0.17 遇到响应代码后紧跟非 ASCII 字符（如 `[ALERT]中文`）会 panic。账户任务会接住它并重试，但服务器若每次都这样回应，该账户就无法同步，P1-11 要留意。
- P1-1 到 P1-4 和 P1-12 在 Windows 和 WSL 上测试全部通过；P1-5 到 P1-10 在本机只跑了 Windows（含 Dovecot），其他系统由 CI 验证。`mail-cli` 在 Windows 上用真实钥匙串手动走过密码账户的添加、列出和删除。系统钥匙串测试要手动跑：`cargo test -p mail-store --lib -- --ignored`，它用单独的服务名，跑完自动清理。
- WSL 里编译时把 `CARGO_TARGET_DIR` 设为 `~/target-v2`，不要和 Windows 共用 `target`。
- 本机 WSL 里装了 Ubuntu 24.04（`wsl -d Ubuntu-24.04 -u dev`），有 Rust 1.100.1、WebKitGTK、Xvfb、xdotool，可以编译和自动测试 Linux 版。P2-4 的做法：用 `cargo build --features tauri/custom-protocol` 编译（先在 Windows 上 `npm run build`）；设 `TAURI_WEBVIEW_AUTOMATION=true`，由 `WebKitWebDriver` 启动程序并执行页面脚本，鼠标用 `xdotool`，外连用 `strace -f -e trace=connect` 看。`gnome-keyring`、`webkit2gtk-driver` 和 `strace` 没装进系统，用 `apt-get download` 加 `dpkg -x` 解压即可用。在 `unshare -rm` 里可以换掉 `/etc/hosts`；也要换掉 `/proc/version` 和 `/proc/sys/kernel/osrelease`，否则 `open` 会认出 WSL，在 Windows 桌面上打开文件。
- CI（`.github/workflows/v2.yml`）跑三个系统和 `dovecot` 任务。有缓存时约 4 分钟，macOS 任务偶尔要多等约 10 分钟才开始；重新编译 OpenSSL 时 Windows 约 23 分钟，macOS 和 Linux 约 7 分钟。每次推送仍要先问用户。
- 运行 v1 的 Tauri 命令行会改写 `src-tauri/Cargo.toml` 的换行符，用 `git checkout` 还原即可。 强行结束 `npm run tauri dev` 可能留下 `colimail-desktop` 进程，要单独关掉。
- 首次编译或升级 `cc` 等构建工具时要编译 OpenSSL，Windows 上约 8 分钟，不是卡死。`cargo clean` 之后要重来一遍。release 版（基准）也要单独编译一次。Git Bash 里若读不到用户环境变量，要手动设置 `OPENSSL_SRC_PERL` 和 `PATH` 里的 NASM。
- `Store` 已关掉 SQLCipher 自己往 stderr 打印的日志（错误照样会返回）。`tests/sqlcipher.rs` 直接用 `rusqlite`，跑测试时仍会看到几行 `ERROR CORE`，属正常。
- `mail-cli` 和桌面版每个新数据目录都会在钥匙串留下 `<profile-id>.data-key`（加上各账户的条目），删目录时要手动用 `cmdkey /delete` 清理。
- Cargo 1.100 会警告未使用的依赖，这类警告不受 `-D warnings` 影响，要自己留意输出。
- Google Cloud 项目：用户 2026-12-20 说明它早已可用，v1 能正常登录，不用再提醒审核。
