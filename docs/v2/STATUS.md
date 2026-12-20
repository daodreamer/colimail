# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-20
**当前阶段：** 阶段 1（邮件引擎），已完成 P1-1
**下一个任务：** P1-2 账户和登录（见 [PLAN.md](PLAN.md)）

## 现状

- 方案、设计、决策和 v1 经验文档已写好。
- 本机已装 Docker，可用来跑 Dovecot。
- Rust 由 `rust-toolchain.toml` 固定为 1.100.1，对 v1 的 `src-tauri/` 也生效。本机默认的 stable 仍是 1.90，未改动。
- `mail-store` 有了 `SecretStore`（系统钥匙串和内存两种实现）、加密数据库、迁移、单写多读（`Store::read` / `write`）和完整表结构。还没有针对各表的读写函数，由用到它们的任务添加。
- 其余四个 crate 还是空的。
- `apps/desktop` 是最小外壳：一个窗口，调用 `query_app_version` 显示版本号。还没有接入引擎，也没装 Tailwind、shadcn/ui 等界面库，用到时再加。`bundle.active` 为 `false`，暂不产出安装包。
- 其余代码全部是 v1（`src/`、`src-tauri/`）。
- 本机编译 OpenSSL 用的 Strawberry Perl 5.42.3.2 和 NASM 3.02 在 `D:\Programs`，已设置用户环境变量 `OPENSSL_SRC_PERL` 和 `PATH`。设置之前就已打开的程序要重启才能读到。

## 未完成的断点

无。

## 未验证

- 桌面外壳在 macOS 和 Linux 上只验证了编译，没有实际开过窗口。
- HTML 邮件显示方案（D-13）在 macOS 上的表现，以及在真实 Linux 桌面上的表现（只在 WSL 的虚拟屏幕里测过）。P2-4 时补测。
- `<link rel="dns-prefetch">` 是否会发出 DNS 查询没有测，清洗时会一并删掉。
- `async-imap` 在真实服务器上的表现（P1-11）。
- 系统钥匙串只在 Windows 上实测了读写。Linux 上只验证了没有 Secret Service 时返回 `SecretError::Unavailable`，有钥匙串时的读写没有测；macOS 完全没测。
- P1-1 的代码没有推送，CI 还没跑过。macOS 上连编译也没有验证。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 真实的 Linux 桌面（虚拟机或实体机），确认输入法和显卡相关问题 | P2-4 |
| Google 和 Microsoft 的 OAuth 凭据文件；Google 项目若在 Testing 状态，把测试账户加入测试用户 | P1-13 |
| Gmail、Outlook 测试账户，各建一个 `Colimail-Test` 文件夹 | P1-13 |
| GMX 测试账户，以及一台能连续运行 72 小时的电脑 | P1-11 |
| Windows 和 macOS 的代码签名证书 | P5-6 |

## 上一个 session 的交接

- 完成 P1-1。Windows 和 WSL 里的 `mail-store` 测试全部通过。系统钥匙串测试要手动跑：`cargo test -p mail-store --lib -- --ignored`，它用单独的服务名，跑完自动清理。
- WSL 里编译时把 `CARGO_TARGET_DIR` 设为 `~/target-v2`，不要和 Windows 共用 `target`。
- 本机 WSL 里装了 Ubuntu 24.04（`wsl -d Ubuntu-24.04 -u dev`），有 Rust 1.100.1、WebKitGTK、Xvfb、xdotool，可以编译和自动测试 Linux 版。
- P0-5 的验证程序是一次性的，没有提交；样本提交在 `crates/mail-render/tests/samples/`，供 P1-7 和 P2-4 使用。
- `v2` 分支已推送到 GitHub，CI 是 `.github/workflows/v2.yml`，三个系统全绿。无缓存时 Windows 约 12 分钟，macOS 和 Linux 约 4 分钟。用户只同意了 P0-3 期间的推送，之后每次推送仍要先问。
- P0-4 在 Windows 上实测：开发版和构建版都能开窗并调用 Rust；构建版的 CSP 拦住了内联脚本和外部请求。本机没有安装 v1，共存测试用的是 v1 开发版（`npm run tauri dev`），两个窗口同时运行且都正常响应，v2 的数据目录独立。
- 运行 v1 的 Tauri 命令行会改写 `src-tauri/Cargo.toml` 的换行符，用 `git checkout` 还原即可。
- 强行结束 `npm run tauri dev` 可能留下 `colimail-desktop` 进程，要单独关掉。
- Windows 首次编译 `mail-store` 及其测试用了 7 分 38 秒（Core Ultra 7 265K，全新目标目录），绝大部分是 OpenSSL。`cargo clean` 之后要重来一遍。
- `Store` 已关掉 SQLCipher 自己往 stderr 打印的日志（错误照样会返回）。`tests/sqlcipher.rs` 直接用 `rusqlite`，跑测试时仍会看到几行 `ERROR CORE`，属正常。
- crate 之间的依赖还没写进 `Cargo.toml`：Cargo 1.100 会警告未使用的依赖，等真正用到时再加，方向见 DESIGN.md 第 1 节。这类清单警告不受 `-D warnings` 影响，要自己留意输出。
- Google Cloud 项目：用户 2026-12-20 说明它早已可用，v1 能正常登录，不用再提醒审核。
