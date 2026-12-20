# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-20
**当前阶段：** 阶段 0（地基），P0-1、P0-2 已完成
**下一个任务：** P0-4 最小桌面外壳（见 [PLAN.md](PLAN.md)）

## 现状

- 方案、设计、决策和 v1 经验文档已写好。
- 本机已装 Docker，可用来跑 Dovecot。
- Rust 由 `rust-toolchain.toml` 固定为 1.100.1，对 v1 的 `src-tauri/` 也生效。本机默认的 stable 仍是 1.90，未改动。
- 根目录 workspace 和五个 crate 已建好，还没有业务代码，只有 `mail-store` 里验证 SQLCipher 的测试。其余代码全部是 v1（`src/`、`src-tauri/`）。
- 本机编译 OpenSSL 用的 Strawberry Perl 5.42.3.2 和 NASM 3.02 在 `D:\Programs`，已设置用户环境变量 `OPENSSL_SRC_PERL` 和 `PATH`。设置之前就已打开的程序要重启才能读到。

## 未完成的断点

无。

## 未验证

- SQLCipher 在 macOS 和 Linux 上的编译（P0-3）。Windows 已验证。
- 无脚本 iframe 加导航层拦截链接的方案（P0-5）。
- `async-imap` 在真实服务器上的表现（P1-11）。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 同意把 `v2` 分支推送到 GitHub，用来跑 CI | P0-3 |
| 可用的 Linux 图形环境（虚拟机或实体机） | P0-5 |
| Google 和 Microsoft 的 OAuth 凭据文件；Google 项目若在 Testing 状态，把测试账户加入测试用户 | P1-13 |
| Gmail、Outlook 测试账户，各建一个 `Colimail-Test` 文件夹 | P1-13 |
| GMX 测试账户，以及一台能连续运行 72 小时的电脑 | P1-11 |
| Windows 和 macOS 的代码签名证书 | P5-6 |

## 上一个 session 的交接

- 完成 P0-1 和 P0-2，没有改动任何 v1 代码。
- Windows 首次编译 `mail-store` 及其测试用了 7 分 38 秒（Core Ultra 7 265K，全新目标目录），绝大部分是 OpenSSL。`cargo clean` 之后要重来一遍。
- `rusqlite` 和 `tempfile` 目前是 `mail-store` 的 dev-dependencies，P1-1 写正式代码时把 `rusqlite` 移到 dependencies。
- SQLCipher 打不开数据库时会自己往 stderr 打印错误日志，P1-1 要决定是否用 `cipher_log` 关掉或接管。
- crate 之间的依赖还没写进 `Cargo.toml`：Cargo 1.100 会警告未使用的依赖，等真正用到时再加，方向见 DESIGN.md 第 1 节。这类清单警告不受 `-D warnings` 影响，要自己留意输出。
- Google Cloud 项目：用户 2026-12-20 说明它早已可用，v1 能正常登录，不用再提醒审核。
