# v2 当前状态

<!-- 每个 session 都会自动加载本文件，保持在约 60 行以内，每行也要短。只写现状，历史看 git log。 -->

**最后更新：** 2026-12-26
**当前阶段：** 阶段 7，2.0.1 的修复和打磨（D-125）。P7-7 以外都已完成
**下一个任务：** P7-7 只差公开发布。标签 `v2.0.1`（`baf3f1f`）和草稿 2026-12-26 已建好，真包检查过，等用户确认；公开后用本机的 2.0.0 更新（D-128），确认后给 P7-7 打勾
**开发分支：** `2.0.1`，已合并到 `main`（`baf3f1f`）。之后的提交还没推送，不在 2.0.1 的安装包里
**已发布：** 2.0.0（2026-12-25，标签 `v2.0.0`）。`Cargo.toml` 已改为 2.0.1，还没有发布

用户报告的问题优先。没有用户当时的要求，不要推送、打标签或发布。

## CI

- `main`（`8de0017`）：2026-12-26 重跑后全部通过。之前失败是 macOS 任务没分到机器，15 分钟后被取消；再遇到重跑即可。
- 2.0.1（`baf3f1f`）：Windows、Linux、Dovecot、CodeQL 和 macOS 的前端任务通过；macOS 的 Rust 任务一直没分到机器，用户 2026-12-26 同意不等，但 `release.yml` 在 macOS 上编译成功。Windows 有一次失败是测试不稳，`d17fb4b` 已修。
- 这个分支要手动启动：`gh workflow run v2.yml --ref 2.0.1`，CodeQL 是 `codeql.yml`。

## 断点（本机都做不了）

- P5-6：在真实 Windows 上从 v1.0.2 更新、MSI 和卸载；macOS 的安装和更新。
- P2-4：在 macOS 上用全部样本验证阅读区。

## 未验证

全部在 [DESIGN.md](DESIGN.md) 第 14 节，按主题排列；新的也写到那里，这里不留。

## 需要用户处理

| 事项 | 最晚何时需要 |
|---|---|
| 公开发布 2.0.1，再用本机装好的 2.0.0 更新，确认账户和邮件都在（D-128） | P7-7 |
| 真实的 Linux 桌面，确认输入法和显卡相关问题；一台 Mac | P2-4、P5-6 |
| 凭据管理器里以 `51bd2a61`、`a9a9aaa6`、`2d79e330` 开头的条目，后两个来历不明（`2d79e330` 的服务名是正式版的）。删之前先确认没有数据目录的 `profile-id` 以它开头。**不能删** `7fe67a64`（正式版）和 `5ab90682`（`.dev-data/real`） | 随时 |
| 2.0.1 做完后可以删编译缓存 `C:\Users\jiong\.cache\colimail-target`（约 37 GB） | 随时 |
| 决定要不要删编辑器的旧版本记录 `.history`（18 MB，含旧的 `.env`，删了找不回来） | 随时 |
| 决定要不要向 SignPath Foundation 申请免费签名（D-121） | 随时 |

## 不看就会出错

- **不能删**：根目录 `src-tauri/` 里的 `colimail.key`（更新的签名私钥）和 `oauth2_credentials.json`，`.env`，整个 `.dev-data`。git 里没有它们，不要运行 `git clean -x`。
- **用户电脑上装着并在用正式版 2.0.0**（两个账户）：不要停止它，不要碰它的数据和钥匙串条目。
- 测试正式版标识的构建一定要加 `--data-dir`，否则它会删掉这台电脑上 v1 的数据（D-109）。
- **不要在 `.dev-data/real` 或它的副本上启用主密码**：两者共用钥匙串条目，另一份会打不开（DESIGN.md 第 7 节“主密码”）。
- `.dev-data/real` 是三个真实账户的开发版数据，还是迁移 0021。现在的程序打开后升级到 0024，旧程序就打不开了；`.dev-data/real-backup-2026-12-23` 是 0019。动它之前先确认没有程序在用。
- 打开它的有两个：`.dev-data/colimail.cmd` 用 `target/release`（`802cf34` 的构建），重新构建前要先退出；`.dev-data/colimail-2.0.1.cmd` 是试用版（`207f27a`），还没有人用过。
- 用真实数据测界面时不要选中邮件，会自动标为已读；直接调用命令。每次连真实账户都要用户同意（DESIGN.md 第 11 节）。
- 真实账户里留着测试邮件，在 `Colimail-Test`、“已发送”和“已删除”里，主题以“Colimail 验收 2322”“测试”“编辑器测试1436”“Colimail 附件测试”开头；另有更早的，Gmail 有 3 封只在“所有邮件”里。各账户的数量见 `git show d0cef03:docs/v2/STATUS.md`。
- Outlook 偶尔在登录后回一次没有代码的拒绝，隔几秒重试即可。

改代码前先看 DESIGN.md 第 13 节，改界面前再读 15.2 和要改的那一小节。测试的做法在第 11 节和 15.18。

## 环境

- **编译用 C 盘的缓存**，比 E 盘的机械硬盘快很多：`CARGO_TARGET_DIR=C:\Users\jiong\.cache\colimail-target`，`CARGO_PROFILE_DEV_DEBUG=0`。
- 首次编译或升级 `cc` 等构建工具后要编译 OpenSSL，约 8 分钟。Strawberry Perl 和 NASM 在 `D:\Programs`；Git Bash 里读不到用户环境变量时，手动设 `OPENSSL_SRC_PERL` 和 `PATH`。
- Docker Desktop 不会自动启动：先看 `docker info`，没开才运行 `docker desktop start`。开着就留着，每次启动都会抢走用户的焦点。
- 系统钥匙串测试要手动跑：`cargo test -p mail-store --lib -- --ignored`。`crates/mail-store/tests/sqlcipher.rs` 打印几行 `ERROR CORE` 属正常。
- 强行结束 `npm run tauri dev` 可能留下 `colimail-desktop` 进程。
