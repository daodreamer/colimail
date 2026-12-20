# Colimail v2 决策记录

**已定的决策不要在新 session 里重新讨论。** 只有出现“改选条件”里的情况，或用户要求时才重开。新决策往后加编号；推翻旧决策时保留原文，标注“已被 D-xx 取代”。

状态：**已定** / **暂定**（等实验结果）/ **待用户决定**

| 编号 | 决策 | 状态 | 改选条件 |
|---|---|---|---|
| D-01 | 外壳用 Tauri 2 | 暂定 | Linux 的 WebKitGTK 出现无法绕过的显示或输入问题 → 外壳换 Electron，引擎不动 |
| D-02 | 核心用 Rust，并独立于外壳 | 已定 | D-03 的两个库都失败 → 整个核心换 .NET + MailKit，不做混合 |
| D-03 | IMAP 用 `async-imap` | 暂定 | P1-11 失败且原因在库本身 → 先换 `io-imap` |
| D-04 | 界面用 React | 已定 | 无 |
| D-05 | 数据库用 `rusqlite` + SQLCipher | 已定 | 某个目标系统上无法编译 → 先试系统 OpenSSL，再不行与用户讨论 |
| D-06 | 搜索用 FTS5，在 Rust 里预先切词 | 已定 | 50 万封时搜索 p95 超过 300 ms 且无法优化 → 评估 tantivy，索引需另外加密 |
| D-07 | 类型生成用 `ts-rs` | 已定 | `tauri-specta` 发布稳定版且确有需要 |
| D-08 | v2 在本仓库 `v2` 分支重写，v1 代码保留作参考 | 已定 | 无 |
| D-09 | 第一版不适配国内邮箱 | 已定（用户） | 用户要求 |
| D-10 | 从 v1 升级时只导入账户，邮件重新同步 | 暂定 | P5-4 前确认 v1 草稿和设置是否也要导入 |
| D-11 | 钱包功能推迟到 v2.0 之后 | 已定 | 用户要求 |
| D-12 | Gmail 和 Outlook/Microsoft 365 只能用 OAuth 添加，不提供密码登录 | 已定（用户） | 用户要求 |
| D-13 | HTML 邮件用无脚本的 sandbox iframe 显示，内容由自定义协议提供，链接由 `on_new_window` 拦截 | 已定 | macOS 上拦不住链接或无法滚动 → 该系统改用带 nonce 脚本的方案 B |
| D-14 | 搜索索引用 FTS5 的 contentless 表，不存原文副本 | 已定 | P1-9 或 P2-6 确实需要 FTS5 自带的摘要或高亮 |
| D-15 | TLS 用 `rustls`（`aws-lc-rs` 后端），证书由操作系统验证 | 已定 | 某个目标系统无法编译，或真实服务器只支持 TLS 1.2 以下 |
| D-16 | 邮件头用 `BODY.PEEK[HEADER.FIELDS (...)]` 拉取，在 Rust 里解析，不用 `ENVELOPE` | 已定 | P1-11 发现某个服务商不支持或明显变慢 |
| D-17 | 打开邮件时下载整封原文，不按部分下载 | 已定 | P2-4 实际使用中，带大附件的邮件打开太慢 → 大邮件先只拉正文部分 |
| D-18 | 搜索索引开 `prefix = '1 2'`，用空间换一两个字的搜索速度 | 已定 | 实际使用中数据库太大 |
| D-19 | 界面文案自己做中英文资源（`src/i18n/`），不用 i18next 等库 | 已定 | 需要复数规则复杂的语言，或第三种以上语言 |
| D-20 | 界面用 Tailwind 4 加 shadcn/ui 的写法，组件用到时再加；弹窗用原生 `<dialog>` | 暂定 | 需要原生元素做不到的组件（菜单、浮层定位等）时再引入 Radix，先在构建版检查 CSP |
| D-21 | 文件夹列表按位置分页（索引里数 OFFSET），取代键集分页 | 已定 | 50 万封时远处的页 p95 超过 50 ms |
| D-22 | 邮件列表用自己写的定高虚拟列表，不用 `@tanstack/react-virtual` | 已定 | 需要不定高的行（如会话视图展开） |

## 理由

**D-01 Tauri 2。** 读信和写信都需要浏览器内核，原生界面也甩不掉 WebView。比 Electron 安装包小，关窗后可以只留引擎常驻。代价是三个系统三种内核，Linux 风险最大，所以 P0-5 提前验证。

**D-02 Rust 核心。** 不用附带 .NET 或 Node 运行时，常驻内存更容易控制。外壳选错可以换，同步引擎和数据模型选错就得重写，所以引擎必须独立。不采用“Rust 核心 + MailKit 只管 IMAP”的混合方案，小团队维护三种语言不划算。

**D-03 `async-imap`。** 2026-12-19 读过 0.12.0 源码，确认有：
- `select_condstore`、`uid_mv`、`uid_expunge`、`append`、`compress`、IDLE
- `Fetch` 上的 `modseq`、`gmail_msg_id()`、`gmail_labels()`
- `run_command` 可发送自定义命令

P1-3 发现它的高层命令会把失败当成空结果，引号字符串也不去转义，而且会在 trace 日志里记录密码，所以只用它收发和解析，其余自己写（DESIGN.md 第 4.4 节）。剩下的依赖很薄，以后改选的代价也小。

没有 QRESYNC，也没有 X-GM-THRID 的读取方法，所以会话用邮件头部归组。默认特性是 async-std，**必须关闭默认特性并启用 `runtime-tokio`**。

v1 用的是另一个库 `imap` 3.0.0-alpha.15（同步阻塞）。v1 跑通过 Gmail 和 Outlook，只能说明服务器端和登录方式没有障碍，不代表 `async-imap` 已验证。git 历史里没有用过 `async-imap` 的记录。

**D-04 React。** 编辑器、虚拟列表和钱包生态更成熟，shadcn/ui 是官方版本。不用 Astro：整个界面都在交互，它只会多出一层。

**D-05 SQLCipher。** 整库加密，搜索索引自动受保护。v1 逐字段加密，后来补了多次漏洞。2026-12-19 读过 `libsqlite3-sys` 0.41 的构建脚本，内置编译会打开 FTS5。2026-12-20 在 Windows 上实测（P0-2，`crates/mail-store/tests/sqlcipher.rs`）：能编译和读写，错误密钥打不开，数据库和 WAL 文件里搜不到明文，FTS5 可用，`rust-lld` 能正常链接 OpenSSL。同一组测试在 CI 的 macOS（arm64）和 Linux（x64）上也通过（P0-3）。`rusqlite_migration` 2.9 依赖 rusqlite 0.43，与 0.44 不兼容，所以迁移自己写。

**D-06 预先切词。** FTS5 自带的 trigram 分词搜不到一两个字的中文。在 Rust 里切好再入库，不用编写和编译 SQLite 插件。

**D-07 `ts-rs`。** 2026-12-19 时 `tauri-specta` 仍是 2.0 的候选版本。

**D-10 升级。** v1 的邮件缓存可以从服务器重新获得，迁移它的风险大于收益。v1 数据库保持不动，升级失败也能退回。

**D-12 只用 OAuth。** v1 已实现并跑通这两家的 OAuth，v1 的添加账户界面也只给它们提供 OAuth。应用专用密码同样不支持。密码登录只留给 GMX 和其他标准 IMAP/SMTP 服务器。具体限制见 DESIGN.md 第 7 节。

**D-13 HTML 邮件显示。** 2026-12-20 用 36 封普通样本和 45 个恶意样本（`crates/mail-render/tests/samples/`，未经清洗）比较了两种方案，环境是 Windows WebView2 和 Ubuntu 24.04 的 WebKitGTK 2.52（WSL 里的 Xvfb）。
- **共同结果：** 两种方案在两个系统上都没有脚本执行、Tauri 调用和 HTTP 请求，也没有让主窗口跳走。唯一的泄露是 `<link rel="preconnect">` 会建立 TCP 连接，要靠清洗解决。
- **选 A（无脚本）的原因：** 去掉 CSP 只留 sandbox 时，A 仍然没有脚本能运行，B 的邮件脚本会运行并外传数据。B 在 Windows 上也拦不住中键点击，仍然需要 `on_new_window`。
- **A 的可用性：** 滚轮、PageDown、页内锚点、图片热区，以及左键、Ctrl+点击、中键、Tab+Enter 打开链接，在两个系统上都正常。
- **原设想的修正：** 原计划在导航层拦截链接，但 wry 0.58 在 Windows 上只监听主页面的导航，所以改为新窗口请求。

**D-14 contentless 索引。** 入库的是切成二元组的文本，直接显示没有意义，存一份只会让数据库变大。`contentless_delete=1` 支持按 rowid 删除，已有测试覆盖。代价是更新时要重新提供全部字段。

**D-15 rustls。** 三个系统行为一致，`reqwest` 默认就用它。证书交给操作系统验证，公司或杀毒软件装的根证书也能用。原想用编译更轻的 `ring` 后端，但 rustls 0.23.49 已将它标为弃用。Windows 上编译 `aws-lc-rs` 不需要额外工具。IMAP 和 SMTP 也用它（P1-3）。

**D-16 邮件头原文。** `ENVELOPE` 由服务器解析，遇到异常邮件时可能拼出无法解析的结构，而一条这样的响应会让整条连接失效。原文以字面量传回，没有这个问题。`ENVELOPE` 也不含会话视图需要的 `References`。编码和地址统一由 `mail-parser` 处理，和正文用同一套代码。

**D-17 整封下载。** 按部分下载要依赖服务器对邮件结构的描述（BODYSTRUCTURE），v1 在 GMX 上就因此出过问题，而且服务器和本地解析出的结构可能不一致。整封原文只需一种拉取方式，解析全在本地，附件离线可用，验签和转发也需要原文。代价是带大附件的邮件要整封下载完才能看到正文。

**D-18 前缀索引。** P1-10 用 50 万封邮件实测：不开时单字和单字母搜索的 p95 约 350 ms，开后是 37 ms 和 56 ms。代价是数据库从 615 MB 涨到约 1 GB，保存邮件慢约六成（500 封仍只要约 20 ms）。边输入边搜索时最先搜的就是一两个字，而且测试机比多数电脑快，所以值得。

**D-19 自己的多语言资源。** 只有中英文，文案几十条，自己写不到 50 行。英文文件定义全部键，中文文件用 `satisfies` 让 TypeScript 检查缺键和多余的键，`t()` 的参数也是键的联合类型，写错会编译失败。Rust 的错误码有测试对照（`i18n.test.ts` 读 `error.rs`）。语言默认跟随系统，可在界面里改，存在 `localStorage`。

**D-20 界面组件。** 主窗口的 CSP 是 `style-src 'self'`：运行时插入 `<style>` 或写 `style` 属性字符串会被拦，React 的 `style` 属性走 DOM 接口，不受影响（P2-2 在 Windows 构建版上用 DevTools 确认）。Radix 的部分组件（如 Dialog 依赖的 react-remove-scroll）会插入 `<style>`，所以先不引入。分隔条自己写，没用 react-resizable-panels，它拖动时也会插入 `<style>` 改光标。`components.json` 已按 shadcn 的约定配置（`@/` 别名、`src/lib/utils.ts` 的 `cn`），以后可以直接 `npx shadcn add`，但加完要在构建版查 CSP 报错。

**D-21 按位置分页。** 键集分页只能从已知的位置往后翻，拖滚动条跳到 50 万封的中间时不知道那里的起点，也给不出滚动条需要的总数。改成按位置取：子查询只在 `placements_by_date` 索引里跳过 OFFSET 行（不碰表和 `messages`），再读这一页。总数由触发器存在 `folders.message_count`：每页现数一次在 50 万封时要 20 ms，还会拖慢同步时的保存。基准结果见 DESIGN.md 第 11 节。代价是同步时位置会移动：前端按 ID 记选择，并在新邮件到来时把视图固定在原来那一行（DESIGN.md 第 8 节）。搜索结果没有滚动条跳转的需求，仍用键集分页。

**D-22 自己的虚拟列表。** 50 万封每行 68 像素是 3400 万像素，超过 Chromium 和 WebKit 的元素高度上限（约 3355 万），`@tanstack/react-virtual` 不处理这种情况。行高固定后，可见范围、缩放和滚动到某行都是几行算术（`virtual.ts`，有单元测试），比在库外面再包一层缩放简单。

## 版本快照（2026-12-19）

仅供起步参考，实际以 `Cargo.lock` 和 `package-lock.json` 为准。

| Rust | 版本 | 前端 | 版本 |
|---|---|---|---|
| tauri | 2.13.1（P0-4 实际采用；`@tauri-apps/api` 要保持相同的次版本） | react | 19.3.1 |
| async-imap | 0.12.0 | vite | 8.4.4 |
| mail-parser | 1.0.6（要求 Rust 1.98） | typescript | 7.1.2 |
| lettre | 0.11.26 | @tanstack/react-virtual | 3.15.4（未采用，见 D-22） |
| rusqlite | 0.44.0 | @tanstack/react-query | 5.108.9 |
| keyring | 4.2.0（v1 用 3.6，API 有变化） | zustand | 5.1.0 |
| ammonia | 4.2.6 | @tiptap/react | 3.35.3 |
| oauth2 | 5.0.0 | tailwindcss | 4.3.5 |
| ts-rs | 12.0.1 | vitest | 5.1.2 |
