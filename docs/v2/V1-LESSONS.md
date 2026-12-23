# v1 的经验和问题

写 v2 对应模块前先看这里。v1 代码是参考，不是要照搬的标准。v1 代码已从本分支删除（P5-5），下面的路径都指标签 `v1.0.2` 里的文件，用 `git show v1.0.2:<路径>` 查看。

## 不要重复的设计

| v1 的做法 | 后果 | v2 |
|---|---|---|
| 几乎每个操作都重新连接并登录 IMAP | 慢，容易触发服务商的连接数限制 | 每账户复用少量长连接 |
| 前端调用同步命令并等待整个列表返回 | 网络慢时界面跟着慢 | 界面只读本地库 |
| 每次同步都拉取全部 UID，再用嵌套循环比对 | 大邮箱下开销按平方增长 | 按需比对，用集合运算 |
| 一次加载并渲染整个文件夹 | 大文件夹卡顿 | 键集分页 + 虚拟滚动 |
| 逐字段加密 | 多处漏掉明文，1.0.2 集中修补 | 整库加密 |
| 附件以 BLOB 存进 SQLite | 数据库膨胀 | 独立的加密文件 |
| 迁移靠忽略 `ALTER TABLE` 的错误 | 真正的失败也被隐藏 | `user_version` 迁移 |
| CMVH 签名内容在 TypeScript 和 Rust 各写一份 | 容易不一致 | 只在 Rust 生成 |

## 已知 bug

通过读代码发现，**没有运行复现**。v2 要为每一条写回归测试。

1. **空文件夹可能一直收不到新邮件。** 首次同步时文件夹为空会记下 `highest_uid = 0`，之后每次都直接返回空。见 `src-tauri/src/commands/emails/sync/sync_core.rs` 的 `highest_uid == 0` 分支。
2. **IDLE 把序号当成 UID。** `UnsolicitedResponse::Fetch { id }` 和 `Expunge(seq)` 给的是序号，v1 当作 `uid` 传给前端，可能更新到别的邮件。见 `src-tauri/src/idle_manager/session.rs`。
3. **UIDVALIDITY 变化后没有清理旧缓存。** 新旧 UID 相同时会保留旧正文，`highest_uid` 也会沿用旧的较大值。见 `sync_core.rs` 和 `cache.rs` 的 `ON CONFLICT`。

## 服务商和协议

- **Gmail 和 Outlook 的登录：** v1 的 OAuth 流程（PKCE、本地回调、令牌刷新）已跑通，v2 沿用这套流程，并且只支持 OAuth（D-12）。不要照搬的一点：`commands/oauth2.rs` 会把回调里的授权码和 state 打印到输出，v2 不能记录它们。另外 v1 刷新时丢弃了服务器返回的新刷新令牌，v2 会保存。
- **GMX：** 批量请求 BODYSTRUCTURE 会出问题，v1 因此单独获取。旧版 `imap` 2.4.1 在 GMX 上最多取到 500 封，升级到 3.0.0-alpha.15 后解决。GMX 必须列入真实账户测试。
- **Gmail：**
  - IMAP 权限是 `https://mail.google.com/`，属于受限权限。
  - 要拿到刷新令牌，授权请求必须带 `access_type=offline` 和 `prompt=consent`。
  - 并发连接太多会报错。
- **Microsoft：** 权限是 `https://outlook.office.com/IMAP.AccessAsUser.All` 和 `SMTP.Send`，端点用 `common` 租户。
- **已发送副本（2026-12-23 实测）：** Gmail 和 Outlook 自己保存，GMX 不保存。Outlook 会换掉 Message-ID，原来的在 `X-Microsoft-Original-Message-ID`。
- **SMTP：** 465 是直接 TLS，587 是 STARTTLS，不能混用。
- **文件夹名**是修改版 UTF-7 编码，界面显示解码后的名字，发命令用原始名字。`[Gmail]` 这类带 `\Noselect` 的文件夹不能 SELECT。
- **Outlook** 会列出“同步问题”“Recoverable Items”等系统文件夹，应默认隐藏。v1 的名单在 `src-tauri/src/models.rs`。
- **Date 头部**可能缺失或格式错误，v1 用 INTERNALDATE 兜底；v2 直接以它为准。
- **Windows 凭据管理器**单条长度有限制，OAuth 令牌可能超长，v1 分段保存，见 `src-tauri/src/security.rs`。

## 可以参考的代码

| 内容 | 位置 |
|---|---|
| 服务商预设 | `src/routes/lib/email-providers.ts` |
| OAuth 流程和凭据加载 | `src-tauri/src/oauth2_config.rs`、`src-tauri/src/commands/oauth2.rs` |
| 邮件 HTML 隔离及测试 | `src/routes/lib/email-html.ts`、`email-html.test.ts` |
| 主密码和密钥包裹 | `src-tauri/src/encryption.rs` |
| 头部解码和日期处理测试 | `src-tauri/src/commands/emails/codec.rs` |
| 附件大小限制 | `src-tauri/src/attachment_limits.rs` |
| CMVH 签名和验签 | `src-tauri/src/cmvh/` |
| 托盘、深链接、单实例、更新 | `src-tauri/src/tray.rs`、`src-tauri/src/setup.rs` |

v1 的整体结构和测试方法：`git show 9424a9b:docs/v1/ARCHITECTURE.md`、`git show 9424a9b:docs/v1/TESTING.md`（标签 `v1.0.2` 里没有这两份）。
