# Colimail v2 设计

本文件描述目标设计。代码写出来以后，以代码为准；两者不一致时，修正过时的一方，并在 [DECISIONS.md](DECISIONS.md) 记录有意的改变。

## 1. 代码结构

```
Cargo.toml              workspace
crates/
  mail-proto/           IMAP、SMTP、OAuth、远程图片；不碰数据库
  mail-store/           数据库、迁移、密钥、搜索、加密文件；不碰网络
  mail-render/          MIME 解析和生成、HTML 清洗；纯函数，不做 I/O
  mail-engine/          账户任务、同步、操作队列、发件箱；组合上面三个
  mail-log/             日志文件和导出，panic 处理；只由程序的入口使用
  mail-cli/             命令行工具，用于调试、自动测试和长测
  mail-test-server/     测试用的 IMAP 和 SMTP 服务器，只作 dev-dependency
apps/desktop/
  src-tauri/            窗口、托盘、通知、更新、命令转发；没有业务逻辑
  webview2/             WebView2 的环境和打印，WinHTTP 的代理；唯一允许 unsafe 的地方（D-106），其他系统上是空的
  scripts/              发布流程用的脚本
  src/                  React 界面
```

**依赖方向：** `desktop → engine → {proto, store, render}`。`crates/` 下任何代码都不能依赖 Tauri，这样引擎能脱离界面测试，以后也能换外壳。

## 2. 运行结构

- 每个账户一个常驻 tokio 任务，独占该账户的同步状态。
- 每个账户一条 IDLE 连接监听收件箱，一条工作连接做同步，打开邮件和预下载时另开一条下载连接，有邮件要发时再开一条发信连接。**连接必须复用**，不能每次操作都登录。
- 入口是 `mail_engine::Engine`：`start` 之后自动发现账户的添加、删除和重新授权，`statuses()` 报告每个账户的状态。细节见 4.5。
- 用户正在等待的请求（打开正文）优先于后台补历史。
- 所有网络等待都有超时，并且能取消。
- 数据库一个写连接（专用线程）加少量读连接，WAL 模式。`rusqlite` 是阻塞的，不能在 async 任务里直接调用。
  - 入口是 `mail_store::Store` 的 `read` 和 `write`：传入一个闭包，在数据库线程的一个事务里运行。`write` 的闭包返回错误或 panic 时整体回滚；一旦排上队，即使调用方取消等待也会执行完。
  - `Store::open`、`close` 和 `SecretStore` 的方法会阻塞，async 代码要放到 `spawn_blocking` 里调用。

## 3. 数据模型

核心原则：**邮件内容和它所在的位置分开存。** 同一封邮件可以出现在多个文件夹或 Gmail 标签下。下面是概要，以 `crates/mail-store/migrations/` 为准。

```sql
accounts(id, email, display_name, provider, auth_kind,
         imap_host, imap_port, imap_tls, smtp_host, smtp_port, smtp_tls, max_message_size,
         state, created_at)

folders(id, account_id, remote_name, display_name, delimiter, selectable,
        role, found_role, chosen_role,  -- 用途：生效的、自动识别的、用户选的，见第 5 节
        uidvalidity, highest_modseq,
        synced_uid_high,      -- 已连续处理到的最高 UID
        backfill_uid_low,     -- 补历史进行到的最低 UID，NULL 表示尚未开始
        last_reconciled_at,
        arrived_until,        -- 见过的最新一封的时间，见第 8 节“新邮件通知”
        message_count, thread_count,  -- 由触发器维护
        UNIQUE(account_id, remote_name))

messages(id, account_id, gm_msgid, message_id_header, in_reply_to, references_json,
         thread_id, subject, from_json, to_json, cc_json, received_at, size,
         preview, has_attachments, body_state,
         blob_key, blob_size, blob_used_at,  -- 下载后的原文，见 4.6
         maybe_orphaned,       -- 可能已不在任何文件夹里，见 4.3
         body_indexed)         -- 正文能否搜到，见第 6 节

placements(id, folder_id, message_id, uid, received_at,
           seen, flagged, answered, draft,
           server_seen, server_flagged,  -- 有未发出的改动时服务器上的值，见第 5 节
           thread_id, is_latest,  -- 见下面的“会话”
           UNIQUE(folder_id, uid))
  -- INDEX (folder_id, received_at DESC, id DESC) 供列表分页

thread_links(account_id, header, thread_id)  -- 会话里出现过的 Message-ID

attachments(id, message_id, part_path, filename, mime_type, size, content_id, is_inline)
dead_blobs(blob_key)           -- 等待删除的加密文件，见 4.6
operations(id, account_id, kind, payload_json, state, attempts, next_attempt_at, last_error, created_at,
           folder_id)          -- 新建、改名、删除的文件夹，见第 5 节
operation_targets(operation_id, message_id)  -- 还没改完的邮件，清空后操作自动删除
label_goals(message_id, operation_id, doubt, checks)  -- Gmail 上正在恢复标签的邮件，见第 5 节“撤销”
departures(operation_id, message_id, folder_id, uid, placement_id, is_copied)  -- 已移走或删除，但服务器还不知道
drafts(id, account_id, subject, to_json, cc_json, bcc_json, body_html, in_reply_to, references_json,
       origin_kind, origin_message_id, origin_message_id_header, quote_intro,  -- 见第 5 节“回复和转发”
       message_id, message_id_header, version, uploaded_version, is_open, ...)  -- 见第 5 节“草稿”
draft_files(id, draft_id, kind, blob_key, filename, mime_type, size)  -- 正文和引用的图片、附件，文件只写一次
draft_quotes(draft_id, html)   -- 清洗过的原文，不再改动，所以不放在每秒重写的 drafts 里
draft_copies(id, draft_id, account_id, folder_id, revision, version, uid, ...)  -- 服务器上有或可能有的各个版本
outbox(id, account_id, draft_id, message_id_header, blob_key, sender, recipients_json, bcc_json,
       state, may_have_arrived, attempts, next_attempt_at, last_error, error_text, rejected_json, ...)  -- 见第 5 节“发件箱”
outbox_sightings(outbox_id, message_id)  -- 服务器上认出来的、发件箱里的那封邮件
origin_marks(id, account_id, message_id, kind, ...)  -- 已回复或转发、还没告诉服务器的原信
settings(key, value)
trusted_senders(address)  -- 总是显示图片的发件人，见第 7 节
arrivals(message_id, is_announced)  -- 新到的邮件，见第 8 节“新邮件通知”
addresses(id, account_id, address, name, words, written, received, together, ..., is_hidden)  -- 见下面的“地址”
signatures(account_id, html, in_new, in_answers)  -- 见第 5 节“签名”
address_progress(before_id)    -- 更新前的邮件里还没数过的，数完就没有这一行
search_index   -- FTS5
```

- 界面和接口只使用内部 ID，**不要**把 UID 或 IMAP 序号暴露给前端。
- `received_at` 用服务器的 INTERNALDATE，不用邮件自带的 Date 头部（后者可能缺失或伪造）。
- 邮件列表按位置分页（D-21）：`messages::list` 接受一个或多个文件夹（统一收件箱，D-27），先只在索引 `placements_by_date` 里数到 OFFSET，再读这一页的行；`messages::count` 读触发器维护的 `folders.message_count`，`messages::ids` 给出一段位置上的邮件 ID（多选用）。子查询里只能选索引里有的列，否则跳过的邮件也要逐行读。
- **会话**（`threads.rs`，D-29）：一封邮件属于它自己的 Message-ID、In-Reply-To 和 References 所在的会话，连到多个时合并，保留邮件多的那个。`thread_id` 是开始这个会话的邮件的 ID，合并后会变。只在同一账户内归组。References 最多取首尾各 50 个。
- `placements.is_latest` 标记每个会话在该文件夹里最新的一封，会话列表只列这些行。写入由 `messages::save` 负责，删除由触发器把前一封补上。会话行的已读、星标看该文件夹里的全部邮件，封数算上其他文件夹（如已发送），但不含只在垃圾邮件和已删除里的；从已删除里打开时则全部显示。
- 合并规则：Gmail 按 `gm_msgid` 合并。其他服务器只在 Message-ID、大小、INTERNALDATE 都相同时合并；Message-ID 缺失时不合并。
- Gmail 的已读和星标属于邮件本身，不分标签。从任一文件夹得知变化时，同一封邮件的所有位置一起更新，以最后收到的为准。`answered` 和 `draft` 以及其他服务器上的副本各算各的。
- 迁移使用 `PRAGMA user_version` 加一小段自写代码，只增不改。数据库版本比程序新时拒绝打开。
- 时间一律存 UTC 的 Unix 秒。枚举存文本，由 Rust 检查取值。
- 所有 ID 永不重用（`AUTOINCREMENT`），界面或钥匙串里的旧 ID 不会指到新的行上。
- **地址**（`addresses.rs`，D-113）：写信时用来补全。第一次见到一封邮件时，在保存它的同一个事务里数它的发件人和收件人，发出一封信时（`outbox::sent`）马上数它的全部收件人，包括密送。每个账户的每个地址一行：写过几封（`written`）、收到几封（`received`）、一起出现在别人的收件人里几次（`together`），和各自最后的时间。
  - 不数：垃圾邮件和草稿里的，用户自己的地址，没人看的地址（`noreply`、`mailer-daemon` 等，但用户写过的算），名称前半部分超过 50 个字符的（多半是程序生成的回复地址）。一封邮件最多数 50 个收件人。
  - 名字优先用对方自己在发件人里写的。里面有 `@` 的名字不用，它可能冒充别人；看不见的字符去掉。
  - 更新前的邮件在后台补上，从新到旧，每 500 封一个事务，中断后从 `address_progress` 继续。
  - **只删邮件时地址还在**，删除账户时一起删掉。“不再建议”（`is_hidden`）也按账户存，用户再给这个地址写信就恢复。它和别的数据一样只在加密的数据库里，日志里没有。
- 删除账户会级联删除它的全部数据。删除文件夹只删 placements，不再出现在任何文件夹里的 `messages` 行由引擎清理（4.3），加密文件也是（4.6）。

## 4. 同步

### 4.1 不可违反的规则

1. **游标和数据在同一个事务里提交。** 先保存邮件、再单独更新游标，或反过来，都会在崩溃时丢信。
2. **IDLE 事件只当作“有变化，去同步”的信号。** 事件里的数字是序号，不是 UID。
3. **空文件夹是正常状态。** `synced_uid_high = 0` 表示“从头开始拉”，不表示“没有可拉的”。
4. **UIDVALIDITY 变化时，该文件夹所有旧 UID 作废**：在一个事务里删除该文件夹的 placements 并重置游标，然后重新同步。不能把旧正文挂到新 UID 上。
5. **`UID SEARCH n:*` 即使没有新邮件也会返回最后一封**，这是协议规定的行为。结果必须过滤掉小于 n 的 UID。

### 4.2 首次同步和补历史

1. SELECT，记录 UIDVALIDITY 和 UIDNEXT。
2. 先拉每个文件夹最近约 500 封的 `UID FLAGS INTERNALDATE RFC822.SIZE` 和列表需要的邮件头（D-16），让界面尽快可用。Gmail 先拉 `X-GM-MSGID`，已知的邮件不再重复拉邮件头和结构。
3. 再从新到旧按 UID 区间后台补历史，每批提交一次 `backfill_uid_low`。每次先用 `UID SEARCH` 查区间里有哪些 UID；UID 稀疏时自动扩大区间。
4. 收件箱优先，然后是已发送和草稿，最后是其他文件夹和 All Mail。
5. BODYSTRUCTURE 单独小批量获取，失败时逐封重试，再失败就等下载正文时判断附件。一封异常邮件不能让整批失败。
6. 一批拉取失败时对半拆开重试，找出出问题的那封。查得到却拉不到内容的邮件也要入库（主题等为空），因为游标马上会越过它，以后不会再拉。整批没有一封成功时视为服务器的问题，游标不动。
7. 服务器拒绝打开的文件夹跳过，不影响其他文件夹。

实现在 `mail-engine` 的 `sync.rs`。`[backfill_uid_low, synced_uid_high]` 是已处理完的区间，`backfill_uid_low = 1` 表示历史已补完。

### 4.3 增量同步

| 变化 | 有 CONDSTORE | 没有 CONDSTORE |
|---|---|---|
| 新邮件 | 拉取 `synced_uid_high + 1:*` | 相同 |
| 标记 | `CHANGEDSINCE` 取回全部变化 | 近期邮件每次比对，更早的定期比对 |
| 删除 | 比对已同步区间内的 UID 集合，触发条件见下 | 相同 |

实现在 `sync.rs` 的 `Run::update`，每次同步时对每个文件夹执行，顺序是新邮件、标记、删除。

**标记**
- 有 CONDSTORE 时，用 `UID FETCH … (UID FLAGS) (CHANGEDSINCE n)` 一次取回全部变化，和新的 `highest_modseq` 在同一事务保存。保存的是 SELECT 时的值，之后的变化留给下次。值没变就不发请求。
- 以下情况改为比对全部标记，再记下新值：本地没有旧值；服务器的值比本地小（服务器丢了状态）；服务器拒绝 `CHANGEDSINCE`。
- 没有 CONDSTORE 时，每次比对最近 500 封，更早的等定期比对。

**删除**
- 触发：补历史完成后，本地数量与 EXISTS 不一致；以及定期比对（每 6 小时，`folders.last_reconciled_at`）。补历史没完成时本地数量必然偏少，**不能**用数量判断，补完时会立即检查一次。
- 只比对 `backfill_uid_low` 到 `synced_uid_high` 之间的 UID，每次 `UID SEARCH` 覆盖约 1 万封，用有序列表比较，不能用嵌套循环。
- 比对时发现服务器有、本地没有的邮件，也会补拉。

**文件夹**
- 服务器的列表里没有的文件夹，本地删除。列表里没有 INBOX 时视为不完整，不删任何文件夹。
- 变成 `\Noselect` 的文件夹（删除了但还有子文件夹）清空邮件，保留文件夹。
- 别的程序改名，在列表里表现为少一个、多一个。`Run::find_moved` 认出它们，原来的行只换名字，邮件不用重新拉取，等待中的改动也还在（D-37）：
  - 打开每个没见过的文件夹，找 UIDVALIDITY 相同的已知文件夹，再比较最近 20 封的 UID、时间和大小（Gmail 用 `X-GM-MSGID`），相同的要多于不同的。没有邮件可比时，这个 UIDVALIDITY 必须没有别的文件夹在用。
  - 旧名字还在列表里时，它的 UIDVALIDITY 必须已经变了，说明是另一个新建的同名文件夹。
  - 子文件夹跟着上级走。反过来，里面的文件夹认出来了，不能打开的上级也就认出来了（`folder_changes.rs` 的 `with_parents`）。
  - 证据不足时当作删除加新建，邮件重新拉取后会接回原来的 `messages` 行。收件箱不参与，因为给它改名只是把邮件移走。

**孤立邮件**：不在任何文件夹里的 `messages` 行，只在所有文件夹都同步完之后才删除。移动的邮件会先从原文件夹消失，提前删除会丢掉已下载的正文。中途单独检查过收件箱时，留到下一遍再删。触发器在 placement 删除时设置 `messages.maybe_orphaned`，这样不用每次扫描全部邮件。

不使用 QRESYNC：`async-imap` 0.12 没有封装它，而降级路径无论如何都要写。以后只在测量证明需要时再加。

### 4.4 连接和错误

`mail_proto::imap` 是唯一接触 `async-imap` 的地方：`Connector` 建立已登录的连接，`ImapSession` trait 提供列文件夹、选择、拉取、查 UID。

- **不要用 `async-imap` 的 `uid_fetch`、`uid_search`、`list` 等方法。** 服务器拒绝命令或中途断线时，它们返回“成功，没有数据”，同步会因此漏信或误删。只用它收发和解析，命令是否成功由 `Connection::run` 判断。
- 命令中途出错、超时或被取消（丢弃 future）后，连接不再可用，后续命令直接返回 `ConnectionLost`。用 `is_usable()` 判断能否复用。
- 超时按“发出命令后多久没收到数据”计算（60 秒），大附件慢慢下载不会超时，两条命令之间的停顿和慢慢上传也不算。连接每个地址最多 15 秒。IDLE 等待期间不计超时，发出 `DONE` 后恢复。
- 连接开启 TCP keepalive（静默 60 秒后每 15 秒探测），否则 IDLE 期间对方消失了也不会知道。
- `idle` 只返回“有没有变化”，不返回是什么变化，因为服务器给的是序号。
- 服务器支持 `AUTH=PLAIN` 时用它登录，否则用 `LOGIN`。登录失败默认算“需要重新登录”，只有带 `UNAVAILABLE` 等代码，或写明连接过多、暂时故障时才算可重试。
- 服务器写的文字放在 `Refusal::text()` 里，只能给用户看，不进日志。
- `fetch` 返回的每一项都可能缺失，同步要自己处理没拿到的项。一条无法解析的响应会让整个连接失效，此时要重连后逐封重试（见 4.2 第 5 条）。
- 错误分三类：可重试、需要重新登录、永久失败。

### 4.5 账户任务

实现在 `tasks.rs`。间隔都在 `Intervals` 里，测试用更短的值。

**两个部分**
- **监听**：独占一条连接，SELECT 收件箱后反复 IDLE，每次最长 25 分钟。它不碰数据库，只通知工作部分“收件箱可能变了”。刚连上时也通知一次，补上连接之前的空档。
- **工作**：独占另一条连接，所有同步都由它做。一次只做一小步，每步之后重新决定最急的事：用户的改动（第 5 节）> 收件箱有变化 > 各文件夹的新变化 > 补历史。补历史每批之间都会让路，新邮件不用等历史补完。
- 两部分各自断线、各自重连。监听断开时，工作部分立即检查一次收件箱，这样很快就能发现断网。

**频率**
- 有 IDLE 时，收件箱的变化立即同步；没有 IDLE、IDLE 被拒绝或监听断线时，每 2 分钟检查一次收件箱。
- 所有文件夹每 10 分钟检查一遍，或由 `sync_now` 触发。所以在别处把邮件移出收件箱后，它最多 10 分钟后才出现在目标文件夹。
- 工作连接闲置超过 1 分钟后，先用 `NOOP` 确认还活着再用。服务器关掉闲置连接是正常的，不显示为故障。

**出错时**
- 可重试：从 1 秒起指数退避，带随机抖动，上限 5 分钟，成功后清零。
- 需要重新登录：停止联系服务器，等账户状态变回 `active` 后自动继续，避免账户被锁。
- 永久失败：10 分钟后再试。
- 解析库的 panic 会被接住，当作可重试的错误处理。
- 重试期间状态保持“重试中”，连上以后才变。

**休眠和网络变化**：每 10 秒看一次系统时间，跳变超过 30 秒就当作休眠过，所有账户立即换新连接。系统的网络变化通知由外壳接收后调用 `Engine::reconnect`。

### 4.6 正文和附件

**下载**
- 打开邮件时下载，其余的在后台预下载（见下）。每次下载整封原文（D-17），存成一个加密文件。附件不单独存，读取时从原文里取出。
- 界面先调 `Bodies::open`（只读本地），返回 `None` 再调 `Engine::download`。后者会等服务器，界面不能等它，要在后台调用，完成后发事件。
- 下载用账户的第三条连接，不和同步互相等待；闲置 5 分钟后断开。最新的请求先下载，没人等的请求直接跳过，1 MB 以上的下载中途没人等了就放弃。
- 连不上服务器时立即报错，不在后台反复重试。
- 一封邮件在多个文件夹时依次尝试。下载前核对 UIDVALIDITY，不一致就当作不在那里。
- 同步时没拿到的邮件头，下载后补上。

**预下载**（D-30，`tasks.rs` 的 `Ahead`）：没打开过的邮件也下载，这样断网时能读，也能搜到正文。
- 账户同步完（`UpToDate`）、没人在等下载时才做。所有文件夹一起按收到时间从新到旧，一次一封，每封之前停 50 ms（`Intervals::ahead`）。每次同步完都重新从最新的找起，所以新邮件总是先下载。
- 只用缓存上限的四分之三（1.5 GB）。算法是：比这封更晚用过的邮件加上它自己放得下，才下载（`mail-store` 的 `bodies::next_missing`）。没打开过的邮件，“用过的时间”记为收到时间，所以缓存满时先清理最旧的。这个比例要明显低于清理后剩下的九成，否则清掉的会又被下载，没完没了。
- 用户打开别的邮件时，1 MB 以上的预下载立即让路，之后重来。
- 下载失败的一小时内不再试（换了新连接则重新计），继续下一封；失败后的停顿逐次加长，最长 5 分钟。登录被拒时不会反复登录。

**解析**（`mail-render` 的 `content.rs`）
- 不作为正文显示的部分全部列为附件，包括邮件日历和内嵌图片，保证什么都不丢。附带的邮件算一个 `.eml` 附件，不展开。
- `html` 是发件人的原样内容，**显示前必须清洗**（P2-4）。
- 附件名在解析时就改成安全的文件名：去掉路径、控制字符和改变文字方向的字符，避开 Windows 的保留名。`mime_type` 由发件人声明，不可信。

**加密文件**（`mail-store` 的 `blobs.rs`）
- 放在数据目录的 `blobs/` 下，名字随机，内容不会修改。格式是版本号（1 字节）、nonce（24 字节）、密文，文件名参与认证，所以文件互换会被发现。
- 先写文件，再在事务里引用它。删除则相反：触发器把不再使用的文件名写入 `dead_blobs`，之后删文件，最后删这一行。崩溃只会留下多余的文件，每小时清扫一次没有引用且超过 1 小时的文件。
- 文件丢失或损坏时，邮件恢复为“未下载”，可以重新下载，附件 ID 不变。

**缓存上限**：所有账户共 2 GB，超过时先清理最久没用的（没打开过的按收到时间算），直到腾出一成空间。最近用过的一封始终保留。清理的只是本地副本，预览和附件列表仍在。

## 5. 操作队列和发件箱

**操作队列**（`mail-store` 的 `operations.rs`，由 `sync.rs` 的 `Run::push` 执行，D-31）
- 本地修改和写入 `operations` 在同一事务，界面立即更新，联网后按账户顺序执行。入口是 `Engine::set_flag`，它只写数据库；每 1000 封一个事务、一个操作，免得别的写入等太久。
- 有未发出的改动时，`placements.server_seen` / `server_flagged` 记着服务器上的值，否则为 NULL。同步得知的新值写到这里，不动用户看到的 `seen` / `flagged`；改动完成或放弃后，再显示服务器的值。所以同步冲不掉本地改动，回滚得到的也是服务器的最新状态，不是当初的旧值。
- 操作的对象按邮件 ID 记，不按 UID。UID 到发送时才查，所以 UIDVALIDITY 变化后，等同步重新找到邮件再发；邮件确实没了，操作随之消失。
- 一封邮件的改动作用于它所在的全部文件夹。Gmail 发一次就够，其他服务器逐个文件夹发，每批最多 500 封，每批完成后就从操作里去掉，中断后从剩下的继续。
- 改了又改回去，且还没发过（`queued`），就什么都不发。发过一次的（`started`）即使没收到回应，服务器也可能已经执行，所以保留它，后面的改动照样发。
- 发送前先记一次尝试和下次时间（从 1 秒起倍增，最长 5 分钟），这样断线、崩溃和解析库 panic 都不会让它马上重来，同步可以先进行。连不上服务器不算尝试。
- 服务器明确拒绝，或 20 次都没成功时放弃：先向服务器查这些邮件的真实标记，已经改成的算成功，其余恢复，并留下一行 `failed`（`operations::failures`），直到用户看过（`dismiss`）或重做了同样的改动。
- 前面的操作在等重试时，后面的也等。所在文件夹还没同步好的邮件除外，它们不挡别人。
- 特殊文件夹优先按 SPECIAL-USE 属性识别，名称匹配只作后备（`mail-engine` 的 `roles.rs`），结果存在 `folders.found_role`。用户在账户设置里选的存在 `chosen_role`，优先于它（`mail-store` 的 `folder_roles.rs`，D-38）。其他代码只看两者合成的 `role`；增删或列出文件夹之后都要重新合成（`folder_roles::apply`）。

**移动和删除**（`mail-store` 的 `moves.rs`，D-33）
- 移动后，邮件的 `placements` 行立即换到新文件夹，ID 不变，UID 是负数；`departures` 记下它在服务器上的原位置。同步时，原位置上的邮件不再显示，本地该有多少封按 `messages::count_known` 算。凡是要用 UID 的查询都要排除负数。
- 服务器用 COPYUID 告知新 UID 时直接填上。没告知或回答丢了，就在同步新文件夹时按邮件本身认出来（`find_again`）；整个文件夹都同步完还没出现的，由 `tidy` 去掉。
- 还没发出时再次移动，合并成从原位置直接到最后的位置；移回原处就取消。发过的不能合并，后一步要等前一步得到 UID。
- 优先用 MOVE。不支持时用 COPY，记下 `is_copied`，再标 `\Deleted` 并清除。重试前先同步目标文件夹，看上次的副本是不是已经到了，避免重复。
- 清除用 `UID EXPUNGE`。**没有 UIDPLUS 时不能直接 EXPUNGE**，它会删除所有标了 `\Deleted` 的邮件，做法见 D-34。
- 放弃时删掉临时位置和 `departures`，把相关文件夹标成要完整比对，马上同步。已经移过去的部分算成功。
- **垃圾邮件**（`moves::junk`，D-111）：就是移到角色为“垃圾邮件”的文件夹；“非垃圾邮件”是从那里移到收件箱，别处的不动。服务商按移动来学习，所以不另写 `$Junk` 标记。没有这个文件夹时返回 `no_junk`，用户可以在账户设置里选。
- 删除就是移到“已删除”。已经在“已删除”里、或账户没有这个文件夹时才彻底删除，存储层要求调用方明确传入 `for_good`，否则不动。等待期间邮件内容还留着，因为服务器可能拒绝。
- **Gmail** 的文件夹是标签：归档是去掉收件箱标签（移到“所有邮件”）；移到“已删除”或“垃圾邮件”会离开全部标签，发一次就够；在“所有邮件”或“已加星标”里操作时，实际替换的是它的收件箱标签或别的标签，免得去掉星标。没有“已删除”文件夹时不能删除，因为那样只会去掉标签。
- 别处有相同的副本时，只动用户正在看的那个文件夹里的；从搜索结果里操作时没有这个信息，全部副本都动。
- **先后**：同一封邮件的前一次移动还没有确定结果时，后一次不发（`moves.rs` 的 `IS_SETTLED`）。否则前一次的回答丢了、文件夹又换了 UIDVALIDITY 时，重发前一次可能删掉刚移回去的唯一一份。前一次的原文件夹里确定没有这封了，就算它已经移走，后一次从新位置继续（`tidy`）。
- **认不出来的不重复复制**：没有 MOVE、复制的回答又丢了时，没有 Message-ID 的邮件无法确认新文件夹里的是不是它（`moves::nameless`），这时不再复制，两边有什么就显示什么。

**撤销**（`moves::undo`，引擎的 `undo.rs`，D-112）
- 归档、移动、垃圾邮件和删除都返回 `Origin`：哪封邮件、哪个位置、原来在哪、Gmail 上还失去了哪些标签。引擎把最近 20 次记在内存里，合计最多 10 万封（最后一次不限），不写数据库。重启后没有可以撤销的，做过和撤销过的都已经在操作队列里。
- 撤销就是移回去，所以三种情况不用分别处理：还没发出的直接取消；正在发送或结果未知的，反向的移动排在后面，按上面的“先后”等它有结果；已经完成的，从现在的位置移回。只动还在目标文件夹里的，被移走的、原文件夹没了的算“无法放回”。服务器拒绝时和别的移动一样恢复并提示。
- 几百封以上分批写时，撤销等整个操作写完再开始。彻底删除的不记。
- **Gmail**（`mail-store` 的 `labels.rs`）：同一封信有几个标签，删除时一起没了，放回时要逐个加回来。把这些步骤排成队会互相依赖，断线后理不清，所以撤销只记目标：本地显示的位置就是这封信最后应有的标签，`label_goals` 里有它；服务器上多出来的位置记在 `departures`。每次要发送时比较两边，算出下一步（`plan`）：移到缺的标签，复制到缺的标签，或去掉多的。Gmail 里同一封只有一份，重复做没有害处。
  - 目标存在期间，用户再移动这封信只是改目标，不另外排队。这封信更早的操作先做完，才开始。
  - 发出后没有回答，或者服务器没说新的 UID，就先完整比较文件夹，再算下一步。一封信最多比较 8 次，还不行就显示服务器上的样子。服务器拒绝时和别的改动一样提示。
  - 其他服务器上从不这样复制。“所有邮件”“已加星标”“已发送”不是标签，信离开“已删除”后自己就在那里，本地先显示，等同步确认。

**文件夹**（`mail-store` 的 `folder_changes.rs`，由 `sync.rs` 的 `Run::push_folder` 执行，D-35、D-36）
- `folders` 始终是服务器上的状态，凡是和服务器打交道的代码都用它的 `remote_name`。用户改了什么只记在 `operations` 里，界面看到的由 `folder_changes::shown` 把两者合起来。所以放弃一个改动只要删掉这条操作。`folders::list` 不含服务器上还没有的文件夹。
- 新建的文件夹马上有一行，这样邮件能移进去；`remote_name` 里先放一个带换行符的占位名，它发不出去。真正的名字到发送时才按上级文件夹当时的名字算出来，所以上级先改名也没关系。
- 只能改最后一级名字，不能换上级。删除会连同子文件夹，从最里层开始，一个文件夹一条操作。
- 与邮件的操作排在同一个队列里，因为它们互相依赖：移到新文件夹的邮件等它建好；删除文件夹等之前移出、移入的邮件；要用的名字还被别的文件夹占着时，等那个文件夹先让出来。
- 还没发出的改名会合并；但新名字现在或中途被别的文件夹占用时不合并，否则顺序会错。没发出的新建又删除，就当没有过。
- **删除前先把邮件移到“已删除”**：直接问服务器文件夹里有哪些邮件，所以本地还不知道的也包括在内。确认空了才 DELETE；移了 5 遍还有新邮件进来就放弃。没有 MOVE 时用 COPY 再删除，重试时先同步“已删除”，不重复复制。没有“已删除”文件夹时，要调用方明确传入 `for_good`；问用户时有、发送时却没有了，就放弃。Gmail 只删标签，邮件留在“所有邮件”。
- 回答丢失后重试会被服务器拒绝（已存在或不存在），这时重新列一遍文件夹，`folder_changes::listed` 认出已经做完的改动。每次同步列文件夹时也这样认，别人恰好做了同样的改动也算完成。
- 特殊文件夹，以及里面有特殊文件夹的，不能改名和删除。其他文件夹全在收件箱里面的服务器上，新文件夹也建在收件箱里面。
- **别人同时改了文件夹**（D-37）：每次新连接后，先列一遍文件夹再发改动；改文件夹、移动邮件之前，列表不能早于 10 秒，因为旧名字发出去可能有副作用：在已改名的上级里新建，服务器会把旧名字又建出来；往旧名字移动邮件后，真实的 Gmail 上多出过一个空标签，虽然命令被拒绝了。服务器拒绝某个改动时也重新列一遍，名字有变化就用新名字重发，没有变化才放弃。两边都改名时以本地为准；要用的名字被别人占了，就恢复并提示。
- 改名和新建后更新服务器的订阅列表（SUBSCRIBE），因为很多邮件程序只显示订阅过的文件夹。我们自己不看这个列表，失败也不管。
- 改名或删除前先切到收件箱，因为各家服务器对正在打开的文件夹处理不同。

**草稿**（`mail-store` 的 `drafts.rs`，由 `sync/drafts.rs` 的 `Run::push_draft` 上传，D-42 到 D-45）
- 写的内容先存到 `drafts`，每存一次 `version` 加一，服务器上是哪一版记在 `uploaded_version`。收件人原样存成 JSON，包括没写完的。
- 有内容的草稿都有一行 `messages`，在草稿文件夹里有一个 placement，UID 为负数，服务器有了以后换成真正的 UID，邮件 ID 不变。所以列表、搜索、会话都不用另外处理，本机和服务器上的同一封也只有一行。`messages.body_state` 是 `downloaded` 但没有 `blob_key`，表示内容在 `drafts` 里。
- **上传时机**：窗口关着时马上传；开着时等停止修改 30 秒，一直在写则最多 5 分钟传一次（`DRAFT_QUIET`、`DRAFT_LONGEST`）。清空了的草稿不传，关窗时删除。退出程序时没传完的，下次启动再传。
- **上传**：IMAP 不能改邮件，每一版都是一封新邮件，头部 `X-Colimail-Draft` 带一个随机的修订号，APPEND 之前先记进 `draft_copies`。是否成功不看命令的回答，而看同步在文件夹里有没有找到这个修订号（`drafts::recognize`，由 `messages::save` 调用）。所以回答丢了、进程被结束都不用特别处理：重试之前先同步一次草稿文件夹，找到了就算成功。
- **删旧版本**：只有更新的一版已经在服务器上找到，才按 UID 删除旧的，而且只删 `draft_copies` 里记着的。换了发件账户也一样：新账户有了，旧账户的才删。没有 UIDPLUS 时按 D-34 删。等待删除的副本不显示，但 `messages::count_known` 要算上它们。
- Gmail 上先移到“已删除”，再从那里彻底删除，免得只去掉标签、旧版本留在“所有邮件”里。2026-12-23 实测，直接从草稿文件夹 EXPUNGE，草稿也会从“所有邮件”里消失；但这可能取决于账户的 IMAP 设置，所以仍用稳妥的做法。
- 三家真实服务器都保留 `X-Colimail-Draft`、Message-ID 和给定的 INTERNALDATE，都有 UIDPLUS 和 MOVE（2026-12-23）。Outlook 会改写邮件，大小和我们生成的不同，所以大小以服务器报告的为准。万一有服务器去掉了这个头部，用 APPENDUID 认；都没有时，同一个版本只传一次，窗口里说明找不到。
- 服务器拒绝时草稿仍在本机，窗口里说明原因，内容有变化或一小时后再试。
- **大的草稿**（D-62）：文件合计超过 3 MB 时，窗口开着就不上传，关窗后只传一次，窗口里写明。超过服务器的 `APPENDLIMIT`（没有报出时用发信的上限）就不传，按“服务器拒绝”处理，草稿只在本机。上传用的是这个账户的工作连接，传完之前它的同步要等；25 MB 在 1 Mbit/s 的上行线路上约 5 分钟。
- **没有草稿文件夹**：新建一个 `Drafts`（走文件夹的操作队列）。失败过就不再建，Gmail 上也不建（是用户把它隐藏了）。这时草稿只存在本机，显示在主窗口的提示条里（`stray-drafts.tsx`，15.13），直到用户在账户设置里选了文件夹。
- **别的程序写的草稿**：打开时读进 `drafts`，不修改就关窗，什么都不变。原有的附件会保留；编辑器表示不了的格式和远程图片会丢（窗口里只说图片会丢，D-100），第一次替换时把原来那封移到“已删除”，不彻底删除。没有“已删除”文件夹时，原件留在草稿文件夹里。
- **两边都改了**：服务器上的那一版不见了，本机没有新改动就跟着删除；有改动或窗口开着就标为 `is_detached`，窗口里提示，本机的内容另传一份，两份都留着。
- 列表里的草稿移动或删除时：已传完的当普通邮件处理；有没传的改动时不能移动，删除要确认，确认后彻底删除；窗口开着时都不行。账户有草稿窗口开着时不能删除账户。
- 会打开同一封草稿的地方都先找已有的窗口（`Api::open_draft`）。

**回复和转发**（`mail-engine` 的 `answer.rs`，D-47 到 D-50）
- 打开窗口时，从已下载的原信算出收件人、主题、头部和引用，建一行 `version` 为 0 的草稿。没下载的先下载，窗口里如实显示。用户没有改动就关窗，什么都不留下。以后就是普通的草稿。
- **收件人**：回复发给 Reply-To，没有则发给 From；Reply-To 只有用户自己时不理它。全部回复把原来的 To 接在后面，Cc 仍放 Cc，去掉重复的和所有账户的地址。原信是这个账户发出的，就发给原来的 To，没有则发给 Cc。去掉以后一个都不剩时（写给自己的信），保留原来的那个。原信里没有任何地址时才为空。
- **主题**：去掉开头已有的标记，只加一个 `Re:` 或 `Fwd:`；有过另一种标记的，保留一个。认得的写法在 `answer.rs` 的 `REPLIES` 和 `FORWARDS`。
- **头部**：References 是原信的 References（没有则用 In-Reply-To）加原信的 Message-ID，最多 30 个，保留第一个和最后的。原信没有 Message-ID 时不写 In-Reply-To，References 只含它引用过的，仍能归进同一个会话。
- **引用**：`mail-render` 的 `quote_html` 清洗原文（第 7 节），存在 `draft_quotes`，不再改动；它的图片在 `draft_files` 里是 `quoted_picture`。前面的说明存在 `drafts.quote_intro`，为 NULL 表示用户去掉了引用；这时原文留到关窗，因为可以恢复。纯文本原信逐行转成 HTML，空格不丢。
- **拼成邮件**（`quotation.rs`）：正文之后是 `<div class="colimail-quote">`，里面是说明和原文，回复用 `<blockquote type="cite">`，转发用 `<div>`。纯文本部分按 `<blockquote>` 的层级加 `>`，转发的原文不加。`find_quotation` 从服务器上的草稿里把它拆出来。
- **转发的附件**：阅读区列出的那些都复制成 `draft_files` 的 `attachment`，去掉的 ID 随保存一起传（`DraftContent.removed_files`）。附带的邮件按 `message/rfc822` 原样写进去；含非 ASCII 字节或过长的行时不能这样写，改成名为 `.eml` 的普通文件。
- `drafts.origin_kind`、`origin_message_id` 和 `origin_message_id_header` 记着回复或转发的是哪封。草稿头部 `X-Colimail-Origin` 也有一份，从服务器读回时按 Message-ID 找回。

**生成邮件**（`mail-render` 的 `build.rs`，D-46）：草稿和要发送的邮件都由 `build_message` 生成，`Purpose::Send` 不带密送和我们自己的头部。结构是 `multipart/mixed`（有附件时）包 `multipart/alternative`，其中 HTML 和正文图片包在 `multipart/related` 里。结果只含 ASCII。没写完的收件人写不进 To，另放在草稿的 `X-Colimail-Unfinished` 里。引擎的 `drafts.rs` 从数据库里的草稿凑齐它要的内容（`compose`），发送时由 `build_outgoing` 调用。
- 附件（`message/rfc822` 除外）一律用 base64。`mail-builder` 会把接近纯 ASCII 的文本文件原样写进去，单独的换行符也不处理，服务器可能改动它，收到的文件就不一样了。
- 用户添加的附件，类型按扩展名定（`mime_guess`）；`.eml` 按普通文件发，因为 `message/rfc822` 不能编码，不保证逐字节不变。
- **大小**：`drafts::sizes` 从数据库算出会进入邮件的文字和文件，`encoded_size` 估出编码后的字节数，不用读文件；估计值偏大，误差约 2%。上限见“发件箱”。
- 发送时用户写的部分由 `outgoing.rs` 加上行内样式：段落没有外边距、空段落里放 `<br>`、连续空格和制表符写成 `&nbsp;`、表格边框、列表、引用、代码、分隔线，外面包一层字体。引用的原文不动，草稿也不加，免得读回来变样。
- 用户选的字体、字号、颜色、突出显示、对齐和缩进，在草稿里就是 `style`，这样别的程序也能显示。发送时 `outgoing.rs` 不照抄，而是拆开重写（`chosen`）：每种元素只认几个属性，值不认识就去掉，颜色统一写成 `#rrggbb`，再和元素自己的样式合并成一个 `style`。所以没有别的样式能混进去。
- 字体（`fonts.rs`，D-102）：草稿里只写名字和类型（`"SimSun", serif`），发送时由 `font_stack` 接上相近的替代，中英文、Windows 和 macOS 都有。名字只能有字母、数字、空格和 `-_.&+()`。最外层的字体和字号来自设置（`Preferences` 的 `compose_font` 等），在放进发件箱时读。
- `Date` 是点发送的时间，带本机时区。中文域名转成 punycode；`@` 前面有非 ASCII 字符的地址不能发（SMTPUTF8 支持的服务器太少），在窗口里显示为无效。

**签名**（`mail-store` 的 `signatures.rs`，编辑器的 `compose/signature.ts`，`mail-render` 的 `signature.rs`，D-115）
- 每个账户一个，带格式，没有图片（v2.0 先不做），最多 64 KB。两个开关：用于新邮件，用于回复和转发（有原信或原文的都算）。
- 打开新的写信窗口时由界面加在正文末尾，原文在它下面另一张卡片里。它是编辑器里单独的一块 `<div data-signature="摘要">`，摘要是放进去时那段 HTML 的 32 位 FNV-1a，两边各算一遍，测试保证相同。
- **换发件账户**时，内容和摘要对得上（没改过）才换成新账户的，没有就去掉；用户改过或删掉的不动。换签名不进撤销记录。已有的草稿不补加。标记跟着草稿存到服务器，所以在另一台电脑上继续时也能换；别的程序改过的草稿没有标记，当普通文字。
- **用户要求插入**（工具栏的“插入签名”，`insertSignature`）：不看“用于新邮件”“用于回复和转发”。没有签名块时加在最后；光标后面有引用的原文时，加在光标所在的段落下面。已经有的不再加第二个：没改过的换成最新的，改过的不动，只滚到看得见的地方。插入能撤销。之后换账户时，新账户的签名也不看那两个开关。
- 只有没改过的签名的信算空的：关窗不问，不存草稿（`own_html`）。查“提到附件却没有附件”时也不看签名。
- **发送时去掉标记**（`build_message`，`Purpose::Send`），HTML 和纯文本里都没有，只剩内容。
- 内容每次读进编辑器都按编辑器认识的格式重新解析，粘贴进去的和正文一样清洗，发送时再按白名单写一遍样式，所以数据库里的 HTML 不会原样进到任何页面。

**发件箱**（`mail-store` 的 `outbox.rs`、引擎的 `sender.rs` 和 `sync/outbox.rs`，D-51 到 D-57）：状态为 `queued → sending → sent | failed | unknown`，另有 `uncopied`（已发出，但存不了副本）。

*发送*（`sender.rs`，每个账户一个任务，和同步互不等待）
- 点发送时先生成并保存完整的 MIME（加密文件）和 Message-ID，再在一个事务里加进 `outbox`、关闭草稿。从这时起草稿不能上传、修改、移动和删除（`IS_LOCKED`），直到确定结果。所以任何时候草稿都在，直到确认发出。
- `mail_proto::smtp` 一步步走 SMTP：登录、MAIL、RCPT、DATA 都得到同意后（`announce`），才提交 `sending`，然后发正文（`ReadySession::send`）。`outbox::begin` 只认 `queued`，所以用户在此之前随时可以取消。
- **什么时候算不确定**：结束正文的那一行发出之前，任何失败都是确定没发出；之后只有 2xx、4xx、5xx 的回答算数，断线、超时、看不懂的回答都是 `unknown`。发正文时不响应重连信号。
- 遗留的 `sending`（进程结束、写数据库失败）在下次取邮件前变成 `unknown`。为此同一份数据只能有一个进程在发送，用 `outbox.lock` 保证。
- 连不上、登录服务暂时不可用时，整个账户等待，从 1 秒倍增到 5 分钟，收信恢复时马上再试，不限次数。和某封邮件有关的临时失败只推迟那一封（4xx 从 1 分钟倍增到 1 小时，断线从 1 秒倍增到 5 分钟），后面的先发，30 次后算失败。5xx 直接算失败。
- 服务器只拒绝一部分收件人时，谁都不发，标为失败并列出被拒的地址和原因。
- 发信服务器拒绝登录时，这个账户排队的邮件全部标为失败，不改账户状态，因为收信可能是好的。令牌刷新失败仍然走账户状态，重新登录后自动发送。

- **大小上限**（D-61）：登录后再发一次 EHLO 读 `SIZE`（`lettre` 不保留它），记在 `accounts.max_message_size`，换了发信服务器就清空。还不知道时，Gmail 和 GMX 用实测报出的值，其他的用程序自己的上限 150 MB。放进发件箱之前先比较，超过就在窗口里拒绝；`announce` 在 MAIL 之前按服务器这次报出的值再比一次，并带上 `SIZE=` 参数。服务器仍拒绝时，552 且没有别的扩展代码、5.3.4 和 5.2.3 说成“太大”，552 5.7.0 说成“内容不被接受”（据 Google 的说明，Gmail 对程序附件这样回答）。

*发出以后*（`sync/outbox.rs`，由工作连接做，断网也不丢）
- 同步存邮件时，按 Message-ID 认出发件箱里的那封（`outbox::recognize`）。Outlook 会换掉 Message-ID，原来的在 `X-Microsoft-Original-Message-ID` 里，两个都认。草稿的各个版本不算。
- `unknown`：反复同步“已发送”（Gmail 加上“所有邮件”）和收件箱（发给自己的），间隔从 10 秒倍增到 1 小时。找到就算已发出；找不到不说明没发出，由用户决定：重发（同一封，同一个 Message-ID）、标为已发出、改回草稿。改回草稿时换新的 Message-ID，否则收件人的程序可能把改过的当成重复的丢掉。
- **某一次的结果未知过，就一直记着**（`outbox.may_have_arrived`），不管再发时是在等待、失败还是又未知：界面不说“没有发出”，再发之前都提醒可能重复；草稿仍然锁着，只能从发件箱改回草稿并换 Message-ID；账户不能删除；继续在服务器上找。等待或失败期间找到了，就算已发出，不再发；`outbox::begin` 在开始发送的同一个事务里再看一次。改回草稿后是另一封邮件，从头算起。
- 确认发出后，在一个事务里删掉草稿（本机和服务器上的）、记下要给原信加的标记。
- 副本：先在“已发送”里找，10 秒后还没有才 APPEND（`\Seen`）。APPEND 的回答丢了就重新找。用户选了别的文件夹时，服务器自己用的那个也会找。没有文件夹时新建 `Sent`，建不了就标为 `uncopied`，由用户重试或放弃。Gmail 和 Outlook 从不 APPEND，找不到也不提示。
- 2026-12-23 用真实账户实测：Gmail 和 Outlook 立即自己保存一份，并在里面写上密送的人；GMX 不保存。Gmail 和 GMX 保留我们的 Message-ID，Outlook 换掉。三家都不把密送告诉别的收件人，都支持 `$Forwarded`。
- 我们自己存的副本在最前面加一行 `Bcc`，用户以后能看到发给了谁；发出去的邮件里从来没有。
- 原信的 `\Answered` 和 `$Forwarded` 由 `origin_marks` 排队，服务器的 PERMANENTFLAGS 不允许时跳过。

## 6. 搜索

实现在 `mail-store` 的 `search.rs`，入口是 `search::search`。命令行是 `mail-cli search <内容>`。

**切词**
- 入库前在 Rust 里切词，再存进 FTS5，这样不用给 SQLite 写自定义分词插件。FTS5 用 `ascii` 分词器，它只按空格切开，不会再动切好的词（默认的 `unicode61` 按旧版 Unicode 判断，会丢掉较新的汉字）。
- 连续的汉字、假名、谚文切成二元组，末尾补最后一个单字：`中文邮件` → `中文 文邮 邮件 件`。
- 其他文字按连续的字母和数字切分，标点都是分隔符。
- 大小写、全角半角、变音符号统一成一种写法，看不见的字符忽略。日文浊点保留，因为它是另一个字。
- 中文之间只隔一个换行时当作连续的，因为邮件程序会把长句折行。

**查询**
- 用空格隔开的各段都要出现，可以在不同字段里。一段之内必须相邻，按短语查询。
- 每段最后一个词可以没输完，按前缀查询：`件*`、`meet*`。两个字以上的中文查二元组，不用前缀。
- 用户输入的符号没有特殊含义，不会变成 FTS5 语法。最多取前 64 段。
- 返回邮件 ID，从新到旧，数量有上限（D-27），行内容另用 `messages::rows` 读。不在任何文件夹里的邮件不出现。
- 命中不多时逐封查日期再排序；超过 2000 封时改为沿 `messages_by_date` 从新到旧走，凑够上限就停，不用读全部命中的日期。
- FTS5 开了 `prefix = '1 2'`，单字和一两个字母的查询不用合并成千上万个词（D-18）。

**索引**
- 索引字段：主题、发件人、收件人（含抄送）、正文、附件名。索引在加密库内。
- 正文索引的是用户看到的内容：有 HTML 时取 HTML 里的文字，因为纯文本版常常只写着“请用支持 HTML 的程序查看”。最多索引前 100 万个字符。
- 索引表不保存原文副本（contentless，D-14）：更新时必须重新提供全部字段，也不能用 `snippet()`。所以标题和正文都由 `search::index` 一次写入，和邮件在同一个事务里。删除邮件时由触发器删除索引。
- 清理缓存不影响索引。`messages.body_indexed` 记录正文是否已入索引。
- 没有下载过正文的邮件（还没预下载到，或超出预下载的空间）只能搜到标题信息，界面要说明搜索范围。
- 以后修改切词规则时，旧索引要重建，否则新旧规则切出的词对不上。

## 7. 安全

**威胁前提：** 邮件内容完全由攻击者控制。v1 曾因 iframe 同时有 `allow-scripts` 和 `allow-same-origin`，导致邮件脚本能调用 Tauri 命令读取凭据。

**HTML 邮件，多层防护（D-13）：**
1. `mail-render` 的 `sanitize_html` 用 `ammonia` 白名单清洗 HTML（`html.rs`），用 `cssparser` 把 CSS 拆成词法单元后重写（`css.rs`）：图片地址改写或换成 `none`，删掉 `@import`、`@font-face`、`position: fixed/sticky` 和 `image-set()` 等能带地址的函数。SVG、表单控件和音视频直接删除。**必须删掉所有 `<link>`、`<meta>` 和 `<base>`**：`<link rel="preconnect">` 会在打开邮件时连接发件人的服务器，CSP 和 sandbox 都拦不住，只有清洗能防。响应头 `X-DNS-Prefetch-Control: off` 防止浏览器提前解析链接的域名。
2. 邮件由 Rust 通过单独的自定义协议（如 `mail:`，Windows 上是 `http://mail.localhost`）提供，放进 `sandbox="allow-popups"` 的 iframe，**不给任何脚本权限**，由 iframe 自己滚动。不用 `srcdoc`，它会继承主窗口的 CSP，丢掉邮件自带的样式。
3. 协议的响应头带 CSP：`default-src 'none'; style-src 'unsafe-inline'; img-src data: <邮件协议>; form-action 'none'; base-uri 'none'; frame-ancestors <主窗口>; sandbox allow-popups`。响应头里也要写 `sandbox`，以防界面漏写 iframe 属性。
4. 主窗口也启用严格 CSP（v1 是 `null`），定义在 `tauri.conf.json`，`frame-src` 只放行邮件协议。它还能阻止 iframe 跳转到别的网站。开发模式的页面由 Vite 直接提供，不带 CSP，所以相关验证必须用构建版。
5. 远程图片默认显示，可疑的邮件才拦截（D-101，见下面“远程图片显示不显示”）。总是由 Rust 代取（`mail-proto` 的 `pictures.rs`），经邮件协议返回，禁止访问本机和内网地址：每次跳转都先解析域名、检查全部地址，再只连检查过的地址，解析失败就不连。**走代理时不在本机解析域名，也绝不改成直连**（D-108、D-117，见下面“图片走哪个代理”）。不带 Cookie、Referer 和程序名。内嵌的 `cid:` 图片也改写成邮件协议的地址。返回的图片按内容判断类型，不是常见位图就当作不存在。

邮件协议的路由在 `mail-engine` 的 `view.rs`：`/message/<ID>`（加 `?remote` 显示远程图片）、`/picture/<附件 ID>`、`/draft/<图片 ID>`（草稿里的图片）、`/quote/<草稿 ID>`（草稿引用的原文）、`/remote/<邮件 ID>?<编码后的地址>`（ID 只用来说明是哪封邮件的图片没加载）。外壳（`message_view.rs`）只加响应头。邮件始终按浅色显示，深色主题下也是白底，因为多数邮件是按白底设计的。

**图片走哪个代理**（D-117）：`mail-proto` 的 `proxies.rs` 懂规则，怎样问系统由桌面版的 `proxies.rs` 传进来。每一跳都重新问，只告诉它协议、主机和端口，因为脚本能看到地址，而路径里常有收件人的编号。结果是直连、按次序的几个代理、或无法确定。

- 环境变量 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY` 优先于系统。
- **Windows**（`webview2` 的 `proxy.rs`）：依次是自动检测、脚本地址、手动的代理（`http=`、`https=`、`socks=`，例外里可以有 `*` 和 `<local>`）。
- **脚本**（`proxies/pac.rs`）：由 Windows 在它自己的进程里跑。WinHTTP 会不声不响地丢掉 `SOCKS5` 等它不认识的项，`SOCKS5 x; DIRECT` 只剩“直连”，所以先下载脚本（最大 1 MB，5 秒），在末尾加几行，把完整的答案编码成一个代理的名字，再从 `127.0.0.1` 的随机端口和随机路径交给它。端口只在跑的时候开着。脚本不写进日志和磁盘。必须用 `WinHttpGetProxyForUrlEx`，旧的 `WinHttpGetProxyForUrl` 会把不认识的说成直连。脚本和答案记 1 分钟，失败记 10 秒。
- **自动检测**没找到脚本，或者找到的地址从来没有给出过脚本，就当作没有，图片照常加载：Windows 默认开着检测，而多数网络没有脚本。用过的脚本突然下载不到，算无法确定。检测超过 10 秒也算无法确定。
- **macOS**：运行 `/usr/sbin/scutil --proxy` 并读它的输出，认得固定的代理、SOCKS 和例外。没有办法跑脚本，设了脚本就是无法确定；自动检测不管。**这部分从来没有在 Mac 上运行过，也没有为 macOS 编译过**：同样的代码在 Linux 上编译过，读输出的规则用表格测试过。
- **Linux**：问 GLib 的 `ProxyResolver`（`gio`），它按桌面的设置回答，也会跑脚本。系统里没有对应的 GIO 模块时它总说直连，脚本出错时有的模块也说直连，这两种我们都分辨不出来；AppImage 里能不能用到系统的模块没有查过。
- **SOCKS** 都由代理解析域名：`SOCKS5` 用 `socks5h`，`SOCKS4` 用 `socks4a`，没写版本的先试前一种。只支持老式 SOCKS4 的代理用不了。
- **几个代理**按次序试。后面的 `DIRECT` 不算：代理连不上时改成直连，正好把代理要藏的告诉了发件人。这比浏览器严格。
- 无法确定或都连不上时不加载图片，引擎发 `pictures_failed` 事件，正文上面显示原因和“重试”。图片的服务器自己有问题时不提示。
- 拦不住的：脚本自己可以解析域名；不写系统设置的 VPN 程序我们看不到。
- 收发邮件不走任何代理，登录和更新用 `reqwest` 自己的判断：读环境变量和系统的固定代理，不认脚本和 Windows 的 `socks=`。

**远程图片显示不显示**（D-101）：由 `mail-engine` 的 `trust.rs` 决定，`query_message` 的 `remotePictures` 告诉界面 `none`、`shown` 或 `blocked`（带原因）；界面按它决定地址里要不要 `?remote`。从上往下，先符合的算：

| 情况 | 结果 |
|---|---|
| 草稿（本机的，或服务器上带 `\Draft` 的） | 拦截，原因 `default`，不能信任：里面可能引用别人的原文 |
| 邮件在垃圾邮件文件夹里 | 拦截，原因 `junk`，不能信任，已信任的发件人也一样 |
| 发件人在 `trusted_senders` 里 | 显示 |
| 收件服务器没能确认发件人 | 拦截，原因 `unconfirmed` |
| 发件人名称里写着邮箱地址，域名和真正的不同 | 拦截，原因 `disguised` |
| 用户关掉了“自动显示图片”（`Preferences::show_pictures`） | 拦截，原因 `default` |
| 其他 | 显示 |

- 后两种可疑的判断在 `mail-render` 的 `sender.rs`，每次打开时从已下载的原文算，不存数据库，所以旧邮件也有效。验证结果取自 `Authentication-Results`：只信最上面一个，和它下面服务器名相同的（有的服务器每种方法写一个头），更下面的可能是发件人伪造的。注意 `mail-parser` 的 `headers.get` 返回的是**最后**一个，要用 `all`。有 DMARC 结果时由它决定；没有时，SPF 是 `fail`（不含 `softfail`）而且没有一个 DKIM 通过才算。没有这个头不算可疑，因为很多服务器不写。
- 名称里的地址只比较域名：公司常在名称里写一个自己的地址，用另一个发（2026-12-24 真实的 8821 封里唯一的误拦）。代价是同一家公共邮箱里的人互相冒充时认不出来。
- 信任按完整地址（小写），所有账户共用。正好有一个发件人时才能信任。
- 看得出来的跟踪像素总是去掉，点了“显示一次”也不加载，也不算“有远程图片”。规则比引用的宽一点：有一个尺寸大于 2 像素的留着，因为可能是分隔线，或窄窗口才显示的图片。没有写尺寸的认不出来。
- 改了信任名单或开关后，界面用 `refreshPictures` 丢掉没有显示的邮件的缓存，否则再打开时会先按旧的结果加载图片。
- 已知的缺口：已发送的邮件、别人的回复按自己的发件人判断，里面引用了可疑邮件的图片时照样加载。

**不带 sandbox 时，自定义协议页面里的脚本能直接调用 Tauri 命令**（Windows 上实测），因为 Tauri 把自定义协议当成本地来源。所以绝不能在没有 sandbox 的窗口或 iframe 里打开邮件协议，也绝不能同时给 `allow-scripts` 和 `allow-same-origin`。

**链接：**
- 清洗时把链接改写成 `/link?<编码后的地址>`，设 `target="_blank"`，并用 `title` 显示真实地址。只有 `#` 开头的页内锚点例外，相对地址的链接去掉 `href`。**浏览器不能知道真实地址**：Chromium 在鼠标按下时就会连接链接的服务器，那时用户还没确认（P2-4 实测，D-23）。
- 点击会触发 Tauri 的 `on_new_window`。处理函数一律返回 `Deny`，解出真实地址后用 `link` 事件交给界面，确认框显示真实域名，用户同意后才由系统浏览器打开：只允许 `http`、`https`、`mailto`，并拒绝应用自己的来源（`tauri`、`ipc`、邮件协议，以及 Windows 上对应的 `*.localhost`）。
- **邮箱链接**（`mailto:`，D-114）不问，直接打开自己的写信窗口（`action_compose_link`，账户是收到这封邮件的那个）。`mail-render` 的 `parse_mailto` 只取收件人、抄送、密送、主题和纯文本正文，附件等其他字段不理；超过 64 KB 的整个不读，最多 100 个地址，换行进不了主题和地址。它像回复一样建一份还没保存的草稿：用户什么都不改就关窗，什么也不留下。
- `on_navigation` 也要设置，只放行应用自己和邮件协议。Windows 上它收不到 iframe 内的跳转，不能单靠它拦链接。

**打印**（`src-tauri/src/printing.rs`、`mail-render` 的 `print.rs`，D-116）：浏览器只会打印整个窗口，也只给窗口自己的文档分页，框架里的内容会被截断。所以每次打印开一个单独的窗口，地址是邮件协议的 `/print/<编号>`，这封邮件是它的顶层文档。这是“邮件只在 iframe 里”的唯一例外，隔离不变：
- 窗口关掉了 JavaScript，响应头仍是 `default-src 'none'`，`sandbox` 后面什么也不给，连 `allow-popups` 都没有，所以链接点了没有反应；`on_navigation` 只放行这一个地址。页面只给编号相同的那个窗口，别的窗口来要是 404。它不在 `capabilities` 里，没有任何接口。
- 页面顶上是主题、发件人、收件人、抄送、密送、日期和附件名，由界面按用户的语言写好，Rust 转义后放进去。邮件正文用引用原文的同一套办法把样式限制在自己的元素里（`html.rs` 的 `scoped`），碰不到上面这些；邮件里定位到上面的内容画在标题块下面，盖不住。邮件自己的 `@page` 被删掉。
- 只印现在看到的：用户切到纯文本就印纯文本，没有显示的远程图片也不加载。
- 页面加载完（包括图片）后弹出打印预览。Windows 上用 WebView2 的 `ShowPrintUI`（`apps/desktop/webview2`），因为 `window.print()` 要脚本和 `allow-modals`；macOS 和 Linux 用系统的打印对话框。
- **Ctrl+P**：主窗口没有关掉浏览器的快捷键，焦点在邮件里时页面也收不到按键，所以在 WebView2 的 `AcceleratorKeyPressed` 里拦下，用 `print` 事件告诉界面；右键菜单里的“打印”也去掉。写信窗口和打印窗口本来就关掉了浏览器的快捷键。
- **不留痕迹**：页面只在内存里，窗口关掉就没了。网页标题固定是 `Colimail`，因为浏览器的历史记录会存标题。退出时打印窗口一起关，不然程序结束不了。2026-12-24 用金丝雀字符串查过：打开预览、取消、退出后，WebView 目录、数据目录和临时文件夹里都没有正文、主题和地址。打印以后，内容在系统的打印队列里，那不归我们管。

**附件**（`files.rs`）：打开时先在数据目录的 `opened/<账户 ID>/` 下写一份只读的明文副本，再交给系统程序。退出时全部删掉，被别的程序锁住的下次启动再删（D-107）；开始退出后不再写新的。只有 `mail-render` 的 `is_viewable` 列出的文档和媒体类型能直接打开，其他（程序、脚本、HTML、带宏的文档、压缩包）只能保存。写出的文件带“来自互联网”标记（Windows 的 `Zone.Identifier`，macOS 的 `quarantine`）。正文没有显示的内嵌图片也列在附件里。

**WebView 自己存的东西**（`web_data.rs`，D-105、D-106）：WebView 的数据目录没有加密，所以用户写的和看的都不能进去。页面自己只在 `localStorage` 存界面设置，邮件协议的回答都是 `no-store`。要防的是浏览器自己记的：
- 所有窗口都必须用 `web_data::open_window` 打开，有测试守住。它关掉常规自动填充，否则输入过的主题、地址会原样记在 `EBWebView/Default/Web Data`；密码的自动保存本来就是关的。
- Windows 上由它创建 WebView2 环境（`apps/desktop/webview2`），打开 `IsCustomCrashReportingEnabled`，崩溃转储就不会发给微软。转储仍会写到 `EBWebView/Crashpad/reports`，每次开窗前和退出时删掉。
- **页面的标题和地址里不能有邮件的内容**：浏览器把它们写进没有加密的历史记录（`History`、`Top Sites`）。写信窗口的主题由命令 `action_name_window` 设成窗口的标题，任务栏照样看得到，页面自己的标题一直是 “Colimail”；不用 `document.title` 和 `on_document_title_changed`，`style-rules.test.ts` 和 `web_data.rs` 的测试守住。邮件和打印的页面没有原来的 `<title>`，地址里只有编号。
- 每次启动、开第一个窗口之前删掉 `Web Data`、历史记录、常用网站、会话等文件（`web_data.rs` 的 `HISTORY`），这样以前的构建记下的也没了。界面设置所在的 `Local Storage` 不动。
- Linux 和 macOS 的 WebKit 没有这两样；进程崩溃时系统自己的记录不归我们管。

**右键菜单**（D-126，P7-1 实测过，**P7-2 还没有实现**，现在仍是浏览器的菜单）：只在 Windows 上。在 `ContextMenuRequested` 里读出位置、目标和各项，`SetHandled(true)`，`GetDeferral()`，把请求发给页面；页面用 `components/menu.tsx` 画菜单；选完后命令回到窗口的线程，`SetSelectedCommandId`，再 `Complete()`。
- **先关菜单，焦点回到原处之后再告诉 Rust 选了什么。** `Popover` 在菜单从页面上拿掉之后才还焦点，所以 `onChoose` 里不能马上调用命令（实验里用 `setTimeout` 推后一步）。复制、剪切、粘贴作用在有焦点的框里，不是右键点的地方。
- 失去焦点就有动作的输入框要认出菜单：`onBlur` 的 `relatedTarget` 在 `[role=menu]` 里时不处理。现在只有 `recipient-field.tsx`；菜单关掉而焦点没有回来时，仍要把字收成收件人。
- **每个窗口只留一个请求**：来了新的先 `Complete()` 旧的；菜单不管怎样关掉都要回答（没有选就不设命令）；窗口的 `Destroyed` 里删掉它的。请求有编号，迟到的回答不理。对象属于窗口的线程，用 `thread_local` 存，用 `run_on_main_thread` 取。
- 换邮件不会自动关掉菜单，请求也还等着，要自己关。
- 只按 `Name` 挑认识的项，不用它的 `Label`（系统的语言，带 `&`），其他一律不要：`back`、`reload`、`saveAs`、`print`、`openLinkInNewWindow`、`moreTools`、`inspectElement`、`other`（例如“导入密码”）等。用到的是 `cut`、`copy`、`paste`、`selectAll`、`copyImage`、`saveImageAs`、`spellcheck`，也有 `undo`、`redo`、`pasteAndMatchStyle`。能不能用看 `IsEnabled`：没有选区时不能复制，剪贴板空时不能粘贴，密码框里不能剪切和复制（硬要执行也不会复制）。点在拼错的词上时没有 `selectAll`。
- `IsRequestedForMainFrame` 对页面自己的内容也说“不是”，不能用。看 `FrameUri` 是不是邮件协议的地址。图片看 `Kind`，`SourceUri` 是空的。
- 位置是 CSS 像素，直接当 `Popover` 的 `place`。菜单键和 Shift+F10 也会来，位置是光标、选区或框的左上角。
- 正文的“全选”见 D-126 的表，只在焦点在邮件框里时用；纯文本视图是页面自己的，用 `Selection` 选那一块，否则整个窗口都被选中（推断）。
- 链接：`LinkUri` 交给 `clicked_link` 还原，不把它当成真实地址。`SelectionText`、`LinkUri` 和建议的词都不能进日志。
- 拼写建议：有 `spellcheck` 项时，用 `SelectionText`（右键会选中拼错的词）自己问 `ISpellChecker::Suggest`，语言和 `webview2` 的 `language()` 一致；选了之后，用 `CallDevToolsProtocolMethod` 的 `Input.insertText` 换掉选区（在编辑器里实测，能撤销），比按次序猜命令可靠。Windows 没有那种语言的词典时（这台电脑没有 en-US），浏览器不标错，也没有这几项。
- 页面在 `contextmenu` 事件里 `preventDefault` 的地方，`ContextMenuRequested` 不会来，所以空白处用它就够了（写信窗口已经这样做）。侧栏现有的菜单也靠它。
- 打开着 `<dialog>` 时，菜单要画在那个 dialog 里（`Popover` 只在有 `opener` 时这样做），否则会被盖住（推断，签名编辑器要注意）。

**写信（D-39 到 D-41）：** 粘贴的内容也可能来自攻击者。
- 粘贴和拖入的 HTML 由 `src/compose/paste.ts` 处理：用 `DOMParser` 解析（不执行脚本、不加载任何东西），再按白名单重新生成，不是从原文里删东西。脚本、样式表、远程图片、表单等都不会带进来，链接只留 `http`、`https`、`mailto`。
- **读粘贴内容里的样式只能用 `compose/css.ts` 的 `css()`，不能用 `element.style`**：`DOMParser` 生成的文档继承页面的 CSP，`style-src 'self'` 让其中的 `style` 属性不生效，读出来总是空的（P5-24）。开发模式没有 CSP，看不出来。`css()` 把同样的文字交给一个不在页面里的元素的 `cssText`，这不受限制，也不加载任何东西。
- **编辑器屏幕上的链接没有 `href`**，地址放在 `data-href`：Chromium 会提前解析页面里链接的域名，鼠标按下时还会连接，光是粘贴就会让对方知道。`editor.getHTML()` 里才有真正的 `href`。
- 正文里的图片由单独的 `draft:` 协议提供（Windows 上是 `http://draft.localhost`），主窗口 CSP 的 `img-src` 只多放行它。不能改为放行邮件协议，那个协议会代取远程图片。Rust 按内容判断类型，只收 PNG、JPEG、GIF、WebP 等位图，不收 SVG。
- 写信窗口关掉了浏览器自带的快捷键和页面的右键菜单，因为刷新会丢掉正在写的内容；`on_new_window` 一律拒绝。

**引用的原文（D-47 到 D-49）：** 和阅读区同样的威胁，还多一层：它会以用户的名义发出去。
- `quote_html` 用同一套白名单，区别是链接和远程图片留真实地址（只有 `http`、`https`、`mailto`，不含应用自己的来源），`cid:` 和 `data:` 图片换成新的 `cid:`，跟踪像素去掉，样式只对引用有效。
- 写信窗口用邮件协议的 `/quote/<草稿 ID>` 显示它，iframe 的限制和阅读区完全相同（`message-frame.tsx`）。显示前再过一遍 `sanitize_html`，所以页面里没有真实地址，也不加载远程图片；点链接没有反应。
- “转为可编辑文字”时，`query_quote` 把清洗过的 HTML 交给页面，只能经 `cleanPastedHtml` 放进编辑器，不能直接显示。

**请求的权限**（`mail-proto` 的 `oauth.rs`）：Google 是 `openid`、`userinfo.email` 和 `https://mail.google.com/`，IMAP 和 SMTP 只有这一个范围可用，它属于 Google 的“受限范围”；用户在授权页去掉它时，登录会失败并说明原因。Microsoft 是 `openid`、`email`、`profile`、`offline_access`、`IMAP.AccessAsUser.All` 和 `SMTP.Send`。都没有多要。2026-12-23 用真实账户刷新令牌并收信成功。Google Cloud 控制台里的发布和审核状态从程序里看不到，用户已确认可用，不用再提醒。

**认证方式（D-12）**

| 服务商 | `auth_kind` | 服务器 |
|---|---|---|
| Gmail | 只能是 `oauth` | `imap.gmail.com`、`smtp.gmail.com` |
| Outlook / Microsoft 365 | 只能是 `oauth` | `outlook.office365.com`、`smtp.office365.com` |
| GMX、其他 IMAP/SMTP | `password` | 预设或手动填写 |

- 由 `mail-engine` 在添加和修改账户时强制检查，不能只靠界面隐藏选项。`mail-cli` 走同一检查。
- 除了 `provider`，还要检查服务器地址：手动配置里填了上表中 Gmail 或 Outlook 的服务器，也拒绝密码，返回“需要 OAuth”的错误码。
- 应用专用密码也算密码登录，同样不支持。
- OAuth 失败或刷新令牌失效时，只提示重新授权，不退回密码登录。
- 向导按邮箱域名识别服务商（D-25）；`provider` 由收信服务器决定，不由界面传入。
- 服务器地址按域名后缀判断，先统一成规范形式（大小写、末尾的点、全角字符）。用自有域名或 IP 指向它们的服务器时识别不出来。
- 密码登录的服务器只允许 TLS 或 STARTTLS，没有明文选项。

**OAuth 流程**
- 账户地址取自授权服务器返回的 ID token，不用用户输入的地址，避免登错账户。因此 Microsoft 比 v1 多申请 `openid email profile`，Google 多申请 `openid`。
- Microsoft 的登录名（`preferred_username`）可能与邮件地址不同，存在 `accounts.login_name`，IMAP 和 SMTP 登录用它。
- 回调只认带正确 `state` 的请求，其他请求（图标、浏览器的空闲连接、别的网页）不会打断等待。
- 令牌在过期前 5 分钟刷新。同一账户同时只有一次刷新；调用方取消等待也会刷新并保存完，否则服务器换了新的刷新令牌而本地没存，用户就得重新登录。
- 刷新被拒（如 `invalid_grant`）时账户标为 `login_required`；令牌有效但 IMAP 服务器拒绝登录时标为 `login_refused`（密码被拒也是它）。两种状态下都不再联系服务器，直到用户重新登录。网络错误、5xx、429 和无法解析的响应不改变账户状态。
- 添加账户时先以 `login_required` 入库，凭据存好后才改为 `active`，中途崩溃不会留下看似正常的账户。
- **浏览器登录成功不代表能收信。** Outlook.com 默认关闭 IMAP，此时授权和取令牌都成功，但 IMAP 服务器拒绝登录（2026-12-21 真实账户实测）。用户要在 Outlook 网页版“设置 → 邮件 → 转发和 IMAP”里打开“允许设备和应用使用 IMAP”，再重新登录。所以 Outlook 账户处于 `login_refused` 时，侧栏和账户设置会写“需在 Outlook 网页版开启 IMAP”；添加 Outlook 账户后，对话框会等到服务器的第一次回应，被拒就在原处提醒（`account-form.tsx` 的 `mayLackImap`）。拒绝也可能有别的原因，所以这句和“认证失败”一起显示。

**凭据和密钥**
- `mail-store` 定义 `SecretStore` trait：真实实现用系统钥匙串，内存实现供测试使用。默认测试不碰系统钥匙串，碰它的测试标 `#[ignore]`。
- 超过 2560 字节的值自动分段保存（Windows 的单条上限）。替换失败时旧值仍然可用。
- `mail-proto` 只接收传进来的令牌和密码，不负责保存；由 `mail-engine` 把两者接起来。
- 密码、令牌只在 Rust 侧，没有任何命令会把它们返回给前端。
- 数据库和邮件文件始终用随机数据密钥（DEK）加密。没有主密码时 DEK 存系统钥匙串；有主密码时见下面“主密码”。
- SQLCipher 密钥、文件加密密钥和凭据加密密钥由 DEK 用 HKDF 按用途分别派生。改主密码只需重新包裹 DEK。
- 数据库已存在但 DEK 丢失时报错，不能生成新密钥。钥匙串读取失败和“没有这一条”必须区分开。
- 邮件和附件文件用 XChaCha20-Poly1305 加密，文件名用随机 ID。
- Linux 没有 Secret Service 时给出明确提示，不能悄悄改成明文保存。

**主密码**（`mail-store` 的 `vault.rs`、`mail-engine` 的 `gate.rs`，D-70 到 D-75）
- 数据目录里的 `master-key` 文件是 DEK 的密文：用户密码（先统一成 NFC）经 Argon2id（128 MiB、3 遍、1 路，参数写在文件里）得到密钥，再用 XChaCha20-Poly1305 加密 DEK，文件头作附加数据。共 101 字节：版本 1、参数 12、盐 16、nonce 24、密文 48。
- **有没有这个文件，就是有没有主密码的唯一依据。** 文件先写成 `master-key.new`、落盘、读回核对，再改名，所以总是要么旧的、要么新的。DEK 总是先在新地方存好，再离开旧地方：
  - 启用：加密各账户的凭据 → 写文件（从这一刻起生效）→ 删掉钥匙串里的 DEK 并确认。删不掉就退回没有密码的状态，退回前先确认钥匙串里确实还有 DEK。
  - 修改：核对现在的密码 → 换掉文件。
  - 关闭：核对现在的密码 → DEK 写回钥匙串并读回核对 → 删掉文件（从这一刻起生效）。
  - 中途结束时，两处都有 DEK 就以文件为准，下次解锁时补删钥匙串里的那份；和文件里的不是同一个就不动它。
- 凭据：有主密码时，钥匙串里各账户的密码和令牌是密文（`Vault` 实现 `SecretStore`，密钥由 DEK 派生，条目名作附加数据）。读取时明文和密文都认，所以加密凭据和写文件不必同时完成；解锁时会把漏掉的明文补上加密。关闭主密码后，已加密的留着，下次保存时变回明文，不影响使用。
- 猜密码：能拿到文件的人只受 Argon2id 的成本限制，所以密码至少 8 个字符，并建议用几个词。坐在电脑前的人连错 5 次后要等 5 秒，之后每次翻倍，最多 5 分钟；次数存在 `master-key.attempts`，重启后重新等满，不看时钟。先记次数再核对，核对时结束进程也不能多试。修改和关闭时输错也算。
- 忘记密码没有办法找回。解锁界面可以清空重来（`Lock::delete_everything`）：先删数据库和邮件文件，最后删 `master-key`，中断后剩下的仍能用密码打开或再清空一次；没有锁定的数据绝不会被它删掉。钥匙串里旧账户的条目删不掉（账户编号只在数据库里），留下的是密文，没有密钥，再也解不开。
- **复制过的数据目录**和原件共用 `profile-id`，也就共用钥匙串条目。启用主密码会删掉那个 DEK，副本就打不开了；把 `master-key` 文件拷进副本，就能用主密码打开。启用前的窗口里写明了会打不开。
- 不防的情况：已经解锁、程序正在运行时能读它内存的程序；启用之前就从钥匙串里拿走 DEK 的人（启用时不换 DEK，否则要重写全部数据）；旧的 `master-key` 文件加旧密码仍能得到同一个 DEK。
- 密码从输入框直接交给命令，提交时清空输入框，不进 React 状态、查询缓存和 `localStorage`；Rust 里用 `SecretString`。浏览器和 IPC 处理过的字符串何时从内存里消失，程序控制不了。

**日志**（`crates/mail-log`，D-76 到 D-78）
- 不记录密码、令牌、密钥、地址、主题、正文、文件夹名、附件名、搜索词、服务器原文和本机路径。账户、文件夹、邮件、发件箱条目用内部编号表示。用户会把日志发给别人，所以按“会公开”来对待。
- 怎样保证：
  1. 只收本仓库自己的 crate 的记录（`format.rs` 的 `SOURCES`），别的库一律不收，也不接 `log`。新加的 crate 要写日志，得加进这张表。
  2. **所有错误类型的 `Display` 只写固定的文字、数字和已知的代码**，不引用任何内容：系统错误用 `describe_io`（种类加错误码），SQLite 只写错误码，钥匙串只写种类，服务器的回应码和 OAuth 错误码不在已知名单里的写成 `unknown`。所以 `%error` 可以放心写。`Debug` 没有这个保证，不要写 `?error`。给人看的服务器原文只能从 `server_text()` 取。
  3. 最后一道：文字里有英文字母、数字和少数标点以外的字符（`@`、斜杠、引号、中文），或者超过 300 字符，整段换成 `(removed)`。它只防疏漏，拦不住一个普通的英文单词。
  4. panic（`panics.rs`）：替换默认的处理，日志和标准错误输出里只写线程名、代码位置（去掉编译电脑上的路径）和写死的文字；拼过内容的信息不写。`main` 里第一件事就是装上它。
- `crates/mail-engine/tests/privacy.rs` 用带标记的内容跑一遍主要流程，查日志和导出的 ZIP。加了会碰到新内容的功能时，把它加进这个测试。
- 写文件：调用的线程只把一行放进内存队列（最多 4096 行），由 `log` 线程写。放不下或写不进去的行只计数，下次能写时写明漏了几行。文件是 `logs/colimail-<编号>.log`，每个最多 1 MB，合计最多 8 MB，30 天没写过的删掉；换文件时用新编号，不改名，所以别的程序开着它也不碍事。拿到单实例的锁之后才开始写，所以同时只有一个进程写。退出时最多等 2 秒写完。只记 INFO 以上，没有调高的开关。
- 导出（桌面版的 `logs.rs`）：ZIP 里只有 `about.txt`（程序、系统、WebView 的版本，数据能不能打开）和名字符合格式的日志文件。用户在系统窗口里选位置，程序不会发给任何人。没解锁、数据打不开、另一个进程占着数据目录时也能导出。

**`mail-cli` 不写日志文件**，它的输出在终端里。

## 8. 前后端接口

- 命令分两类：`query_*`（只读本地库）和 `action_*`（写本地库并入队）。**没有任何命令会让界面等待服务器**，添加账户和修改登录方式除外。
- 添加账户（`mail-engine` 的 `setup.rs`）：`query_account_setup` 按地址给出登录方式和服务器，不联网。`action_add_password_account` 先登录收信服务器，再登录发信服务器，都成功才保存；先后进行，这样密码错了只算一次失败。`action_add_oauth_account` 打开浏览器并等到登录完成。同时只有一次尝试：新的会取消旧的，`action_cancel_attempt` 或关闭窗口也会取消，从而释放回调端口。
- 修改账户：`query_account_settings` 返回可以改的内容，不含密码。`action_change_password_account` 先做同样的登录测试，失败时什么都不变；不填密码就用已保存的那个，换了服务器地址则必须重新输入（D-28）；只改名字不联网，OAuth 账户用 `action_rename_account`。`action_reauthorize` 用浏览器重新登录，登录的不是同一个账户就拒绝。成功后引擎立即用新设置重连这个账户，已同步的邮件保留。
- 旧密码的连接可能在用户改完密码之后才被拒绝。`Accounts::connect` 被拒后会核对用的是不是当前的设置和凭据，不是就用新的再试，不会误标成 `login_refused`。
- 删除账户：`action_remove_account` 删掉钥匙串条目、数据库里的全部内容和邮件文件后才返回，不等服务器，除非正在刷新令牌（最多等到请求超时）。20 万封没有正文的邮件约 3 秒。桌面版随后删掉 `opened/` 里该账户的附件副本；别的程序正在用、删不掉的，下次启动时再删。
- 发信服务器的错误码都以 `outgoing_` 开头，界面据此提供“跳过发信测试”。账户状态对界面仍是 `login_required`，服务器拒绝登录时 `code` 是 `login_refused`，登录失效时为空。`ApiError.serverText` 是服务器对拒绝的说明，不进日志；账户表单不显示它（D-100），发件箱用的是 `OutboxEntry` 里自己的那一份。
- 接口层在 `mail-engine` 的 `api.rs`（`Api`），桌面端的命令只是转发，没有逻辑。
- 邮件列表按位置取，`Mailbox` 指定一个文件夹或全部收件箱，`conversations` 决定一行是一封邮件还是一个会话：`query_messages(mailbox, conversations, offset, limit)` 返回这一段和总数（同一个读事务，两者一致）；`query_message_ids` 返回一段位置上的 ID，Shift 和 Ctrl+A 多选时用，不限条数。`query_search` 返回最多 1 万个 ID 和 `hasMore`，再用 `query_rows(ids)` 读看得见的那几页。
- `query_conversation(message_id)` 返回这封邮件所在会话的全部邮件，新的在前，最多 500 封。
- 打开未下载的正文时立即返回 `downloading`，在后台下载；完成后由事件通知，失败时发 `download_failed`。同一封邮件同时只下载一次。
- `action_mark(targets, mark, value)` 改已读或星标，写完本地库就返回。`Targets` 是一组邮件 ID，或一组会话 ID 加所在的 `Mailbox`，后者由 `threads::to_change` 换成邮件（D-32）。
- `action_move`、`action_archive`、`action_junk`、`action_delete` 也只写本地库。没有合适的文件夹时返回 `folder_unavailable`。`action_delete` 发现有邮件会被彻底删除时什么都不做，返回 `confirm` 和封数，界面问过用户后再带 `for_good` 调用。
- `action_create_folder`、`action_rename_folder`、`action_delete_folder` 同样只写本地库。名字不能用、重名、文件夹不能改时立即返回错误。删除前界面先调 `query_folder_deletion`，得到子文件夹数和邮件的去向（移到已删除、留在所有邮件、彻底删除），问过用户再删。`FolderView` 的 `canChange` 和 `canContain` 决定菜单里有哪些项。
- `query_folder_choices` 列出可以指定文件夹的用途（归档、已删除、垃圾邮件、已发送、草稿），各有用户选的和自动找到的；Gmail 返回空列表。`action_choose_folder` 只写本地库，不告诉服务器，传 `null` 就是恢复自动。没有归档文件夹时，归档返回 `no_archive`，提示用户去账户设置里选。
- `query_undo` 返回最近一次能撤销的操作（种类和封数），`action_undo(id)` 撤销它，传 `null` 就是最近一次；返回放回了几封、哪些、几封无法放回，没有可撤销的返回 `null`。
- `query_failures` 列出服务器没有接受、已经撤销的改动，`action_retry_failure` 重新入队，`action_dismiss_failure` 删掉记录。失败记录有变化时，事件里会有它的账户 ID。
- 正文的 HTML 不经过命令传给前端，清洗后由单独的协议提供（第 7 节）。

- 写信：`action_compose(account_id)` 打开一个写信窗口，`action_edit_draft(message_id)` 打开草稿，已经开着就切换过去。`action_answer(message_id, kind)` 打开回复、全部回复或转发的窗口，不等下载；草稿不能回复。`query_stray_drafts` 列出没有文件夹可放的草稿。其余命令只在写信窗口里有效，按窗口标签（`compose-<编号>`，编号只在进程内有效，由 `compose.rs` 对应到草稿）认出是哪一封：`query_composition` 返回窗口要显示的内容，正文没下载时返回 `downloading`；`action_save_draft` 写进磁盘后才返回；`query_draft_state` 说明服务器有没有最新版本；`query_quote` 返回引用的原文，只用来放进正文；`action_add_picture` 用二进制请求体接收图片并返回 ID；附件的命令见下；`action_close_composition` 保留草稿并关窗，`action_discard_composition` 删掉草稿并关窗。`action_show_mailbox` 把主窗口放到前面，关掉了就重新打开。

- 附件（`mail-engine` 的 `files.rs`，D-58）：`action_pick_files` 由 Rust 打开选文件的窗口，返回每个文件的名字、大小和一个 ID，或者不能添加的原因；**页面从不提供路径，也得不到路径**。拖放和粘贴的文件用 `action_start_file` 登记，再用 `action_add_file_part` 按顺序传二进制内容，每段 2 MB。两种最后都调 `action_finish_file`：读完、写成加密文件，在一个事务里加进草稿，草稿的版本加一。`action_cancel_file` 随时取消。没加完的只在内存里，进程结束就没有了；事务之前写好的加密文件由每小时的清扫删掉。单个文件最多 100 MB。`action_open_draft_file` 和 `action_save_draft_file` 与阅读区的附件规则相同。
- `query_draft_state` 和 `action_save_draft` 的返回值里有整封邮件的大小和上限。

- 发送：`action_send_composition` 存草稿、放进发件箱、关窗，不等服务器；没有收件人、有无效地址、还有文件没加完（`files_pending`）或太大（`message_too_large`）时返回错误，窗口继续。`query_outbox` 列出还没发出和需要用户处理的邮件，`action_retry_sending` 再发（或再存副本），`action_edit_unsent` 取出来打开写信窗口，`action_confirm_sent` 标为已发出，`action_dismiss_copy` 不要副本了。发件箱有变化时，事件里会有它的账户 ID。发件箱里还有这个账户的邮件（`outbox_in_use`）或者它的信正在写信窗口里打开（`draft_open`）时，不能删除账户，界面说明先做什么。

**变更事件**
- `mail-store` 在写连接上装临时触发器，记下每次写入改动的账户、文件夹和邮件，提交后通知订阅者（`Store::subscribe`）。同步、下载和以后的操作队列都不用自己报告。同步游标、缓存使用时间这类看不见的改动不算。
- `Api::events` 把变化合并约 100 ms 再发出，账户状态的变化也算作账户变化。事件只有 ID，前端据此让 TanStack Query 重新读取（`apps/desktop/src/queries.ts`），不在事件里传数据。一次改动超过 1000 封邮件时只说“很多”，前端重读全部邮件相关的查询。
- 窗口要有 `core:event:allow-listen` 权限（`src-tauri/capabilities/`），否则收不到事件。监听失败时界面会提示。

**类型**
- TypeScript 类型由 `ts-rs` 从 Rust 生成，放在 `apps/desktop/src/bindings/`。`cargo test` 检查它们是否最新；修改后运行 `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p mail-engine --test bindings`。
- 整数生成为 `number`。ID 和时间都远小于 2^53，不会丢精度。
- 错误带稳定的错误码（`ApiError.code`），文案由前端翻译。

**界面结构**（`apps/desktop/src/`）
- `Shell.tsx` 是三栏（15.8）：底板上的 `panes/Sidebar`（账户、状态、文件夹树、写信和设置的按钮），和两张卡片 `panes/MessageList`、`panes/ReadingPane`。打开着哪个文件夹由 `place.ts` 的 `usePlace` 决定，和侧栏有没有画出来无关：窗口窄于 1000 像素时只有图标的窄条（`panes/Rail`），完整的侧栏在抽屉里（`components/drawer.tsx`）。两栏之间的空隙可以拖动或用方向键调整，宽度、收起的账户和主题、语言一起存在 `localStorage`（`settings.ts`），只存界面偏好，不存邮件内容。
- 文件夹树由 `folders.ts` 按 `FolderView.path` 生成：有角色的文件夹排在最前（顺序见 `ROLE_ORDER`），连同它的子文件夹；其他按名称排序。只含子文件夹、本身打不开的层级如果下面没有东西就不显示。`path` 由 Rust 按服务器的分隔符切分。
- 窗口没有系统标题栏（Linux 除外）：按钮和拖动区在 `components/window-chrome.tsx`，Rust 那边是 `chrome.rs` 的 `action_window` 和 `query_window`，它们不需要 `Api`，锁定和数据打不开时也能用。所有弹窗都用 `components/dialog.tsx`（15.7、15.14）。
- 文件夹的操作在行尾的“…”按钮或右键菜单里（`components/menu.tsx`，画在 `body` 上，不会被窗格裁掉），键盘上用 Tab 移到按钮，或按菜单键；顶层的新文件夹和账户设置在账户标题的“…”按钮或右键菜单里。对话框在 `components/folder-dialogs.tsx`。打开着的文件夹被删掉后，回到该账户的收件箱。
- 邮件列表（`panes/MessageList`）每行固定 76 像素（`panes/ListRow.tsx`，15.10），只渲染看得见的行（`virtual.ts`），只读这些行所在的页（`message-rows.ts`，每页 100 封）。离开视野的页 10 秒后从缓存删掉，所以内存不随滚动增长。总高度超过 800 万像素时按比例缩放滚动条（浏览器元素高度上限约 3300 万像素，50 万封就超了），滚轮仍按行滚动。相邻的页立即读；拖滚动条这种远跳要停 60 ms 才读，否则途经的每个位置都会排队查询。
- 选择按邮件 ID 记（`selection.ts`）：单击、Ctrl 加减、Shift 选一段、Ctrl+A 全选，方向键加 Shift 扩展。同步时上方来了新邮件，选择不变，列表顶端那一行也留在原处；只有滚到最顶时才让新邮件出现在眼前。
- 列表组件不管数据从哪来：`panes/MailboxMessages`（文件夹和统一收件箱）和 `panes/SearchResults` 各自提供行和按位置取 ID 的函数。
- 按会话显示是默认的，在设置的“外观”里切换（`settings.ts` 的 `conversations`）。这时列表的选择记的是会话 ID，来了新邮件选择不变。搜索结果总是一行一封。
- **谁**（D-110）：`MessageRow` 有收件人和抄送各前 3 人和总数，`isOutgoing` 说这一行该写对方还是发件人；怎么写在 `message-people.ts`，列表、会话的各条和飞走的信都用它。`isOutgoing` 由 Rust 决定：列出收件箱时总是否；在“已发送”或“草稿”里的总是是，别的程序用别名发的也对；其他文件夹看发件人是不是这个账户的地址。搜索结果和会话不属于哪个文件夹，只要邮件也在“已发送”或“草稿”里就是是。全部收件人（含密送）在 `Opened` 里，从已下载的原文读，所以不占数据库。
- 阅读区（`panes/ReadingPane`，15.11）只显示会话里的一封，其他的叠在它后面，按 O 或点“5 封”展开，点击或按 N、P 切换。会话里来了新邮件时，正在读的那封不会被换掉。会话里显示其他文件夹里的封数，所以任何文件夹变化都会刷新它。
- 已读和星标（D-32）：阅读区顶条的按钮和快捷键 U、S 改正在读的那封；选了多行时，U、S 和阅读区里的按钮改全部选中的行，U、S 按当前那一行的相反状态来定。鼠标移到列表的一行上会出现星标，点它不会打开邮件；它对读屏软件隐藏，因为 `option` 里不能放按钮，键盘用 S。列表有键盘焦点时，焦点框在当前行上。界面不自己先改显示，等事件来了再读，构建版里约 0.14 秒。
- 回复、全部回复、转发：顶条的按钮和快捷键 R、A、F，针对正在读的那封，会话里也是；选了多行时不起作用。按住不放只开一个窗口。
- 移动、归档、垃圾邮件、删除：快捷键 E、M、`!`、Del 和多选时的按钮针对列表里选中的行，会话行是整个会话在当前文件夹里的部分；阅读区顶条的按钮和快捷键一致，只针对会话里一封的在邮件的“更多”菜单里，每种情况见 15.11 的表格。之后自动打开下一行。M 打开选文件夹的窗口（`components/move-dialog.tsx`），可以输入名字筛选；不同账户的邮件不能一起移动。彻底删除的确认框默认停在“取消”。
- 从搜索结果里删除、标为垃圾邮件（或不是）的邮件仍能搜到，但用户已经处理完了，所以由界面在这次搜索里隐藏（`Shell.tsx` 的 `hidden`）。
- 正文显示满 1 秒后自动标为已读（`MessageCard.tsx` 的 `READ_DELAY_MS`）。
- 会滚动的容器都要有 `relative`：里面的 `sr-only` 文字是绝对定位，否则不会被裁住，会把整个页面撑得比窗口高。
- **打印**（第 7 节）：正文上方的按钮、`Ctrl+P` 或邮件卡片的“更多操作”，`action_print` 打开打印窗口。邮件还没下载好时没有。
- **签名**：`query_signatures` 返回有签名的账户，`action_set_signature` 保存。只有一个编辑器（`SignatureDialog`，`components/signature-settings.tsx`），从三处打开：设置里的“签名”、账户设置里的“签名”一行、写信窗口。改了就存，停 0.5 秒或关弹窗时，后面的设置立即跟着变；编辑器很大，打开时才载入，而且不用 `Suspense`，它会把里面的东西藏起来再显示，编辑器那时不在页面里。写信窗口用 `action_edit_signature` 显示主窗口，主窗口收到 `edit-signature` 事件后用 `action_take_signature_request` 取账户；刚打开的窗口自己会问一次（`signature-request.ts`），和点通知一样。
- **地址补全**（`compose/suggestions.tsx`，15.15）：`query_addresses(text, accountId, excluded)` 返回最多 8 个人，`action_hide_address(address)` 不再建议。
  - 输入的每一部分都要是名字或地址里某个词的开头，中文按单字找，任何位置都行；大小写、重音和全半角不分，和搜索用同一套切词。`@` 后面的部分也能找，但排在最后，因为大家的服务商都差不多。
  - 顺序：写过信的，收到过信的，一起出现过的；同一类里看次数和最近的时间，正在用的账户算四倍。所有账户一起找，同一个地址只出现一次。按这个次序一类一类地查，够 8 个就停，每类最多比较 1000 个；全部地址放在一起分组排序，10 万个时一个字母要 750 毫秒。
  - 已经写完整的有效地址，默认不选中任何建议，所以 Enter 不会把它换成别人；其他时候选中第一个。结果还没回来就按了 Enter 或 Tab，等这次输入的结果，不用上一次的。
- **撤销**（`components/undo-notice.tsx`，15.13）：移走邮件的命令结束后（成功或只成了一部分），界面用 `query_undo` 看有没有新的，有就提示 8 秒。`Z` 和 Ctrl+Z 撤销最近一次，可以连着按；焦点在输入框里时不响应。放回一封时在列表里选中它；从搜索结果里移走而隐藏的会重新出现。
- 没有成功的改动显示在主窗口的提示条里（`components/failures.tsx`，15.13），直到用户重试或关掉。刚按下就失败的（“操作失败”“无法打开邮件”）按“关闭”关掉，下一次操作或最后一个账户删掉时也消失。
- 统一收件箱只在有两个以上账户时出现，并且是默认打开的位置。它和搜索所有账户时，每行显示所属账户的短名字（`account-tags.ts`），读屏软件读完整地址。
- 搜索框（`components/search-box.tsx`，状态在 `search.ts`）一直在列表上方：停止输入 200 ms 后搜索，输入法组字时不搜；新结果到之前保留旧结果；Esc 或打开任何文件夹结束搜索。结果上方写明没下载过的邮件不搜正文。同步时最多每秒重新搜索一次，行的已读、星标变化则立即刷新。
- 添加和修改账户的弹窗是 `components/add-account.tsx` 和 `account-settings.tsx`，共用 `account-form.tsx` 里的表单，只在打开时渲染，关闭后密码不留在内存状态里。账户设置里的“特殊文件夹”选了立即生效，不用按保存。Gmail 和 Outlook 的步骤里没有任何输入框。
- **写信窗口**（`src/compose/`，D-39）：每封信一个独立窗口，入口是单独的 `compose.html`，主窗口不加载编辑器。主窗口关掉后写信窗口照常工作，有按钮能重新打开主窗口。设置改变时，其他窗口靠 `localStorage` 的 `storage` 事件跟着变。
  - 保存（`saver.ts`）：停止修改 0.5 秒后保存，一直在改则每秒一次；一次只存一份，失败后每 3 秒重试。窗口失去焦点时马上保存。没碰过的信不保存。顶条写明在哪里：正在保存、已保存待上传、已保存，还没有要保存的就空着；没存上时顶条只写“保存失败”，原因在信纸顶上（15.15）。
  - 回复和转发的原文是编辑器下面单独的一张卡片（`quote.tsx`），可以收起（15.15），可以去掉、恢复或转成可编辑文字；说明由 `quoteIntro` 写。回复时焦点在正文，转发时在收件人。
  - 附件（`attachments.tsx`、`files.ts`）：按钮、Ctrl+Shift+A、拖放、粘贴。一个接一个地添加，显示进度，可以取消；失败的留在列表里说明原因，直到用户关掉。拖动文件时窗口上显示各处会怎样：正文上放图片是内嵌，其他地方都是附件。引用的原文在 iframe 里，会吞掉拖到它上面的文件，所以鼠标没有真正移到上面时，它不接收指针事件。关窗要等文件加完；有没加上的就不关，让用户看到。
  - 大小超过上限时用红字说明；没超过上限但超过 25 MB 时提示对方可能收不了。容易被拒收的类型（`is_often_refused`，照 Gmail 的列表）只提示，不禁止（D-59）。
  - 收到关窗请求时，Rust 先拦下并发 `compose-close` 事件，页面存完再调用 `action_close_composition`；存不了就问用户。页面 3 秒没有反应时，再关一次就直接关掉，已存的内容仍在。结束进程时留下的 `is_open` 由下次启动的 `compose::recover` 清理。
  - 从列表打开草稿要双击、按回车，或点阅读区的“继续编辑”；单击只预览，免得用方向键翻看时弹出一堆窗口。
  - 自己存的 HTML 原样放回编辑器（保留连续空格）；来自服务器的（`isRaw`）先像粘贴一样清洗。
  - 地址由 `addresses.ts` 解析，认识 `名字 <a@b>`、引号、全角字符和中文标点。逗号、分号、回车或离开输入框时变成地址块；无效的显示为红色，双击或按回车可以改，Backspace 和 Delete 删除。域名可以用中文（发送时要转成 punycode），`@` 前面不行。
  - 发送按钮和 Ctrl+Enter（`Compose.tsx` 的 `send`）：正在输入的地址先变成地址块；主题为空、或提到附件却没有附件时先问，合成一次提问；发送期间整个窗口不能操作。Ctrl+Enter 在捕获阶段处理，否则编辑器会换行。
  - 缺少附件（`mentions.ts`，D-63）：看用户自己写的正文和主题，不看引用；回复的主题也不看，那是对方写的。按分句找中文、英文、德文里表示“我附上了”的说法，同一分句里说的是对方的附件、没有附件等情况时不算。正文里有内嵌图片，说的又是图片时也不算。例子在 `mentions.test.ts`，误报或漏报就往里加。
  - 字体、字号、颜色和段落格式在 `formats.ts`（D-103）。**在 HTML 里是 `style`，在屏幕上是 `data-*` 属性**：颜色随主题变，深色主题下显示亮一些的，发出去的不变（`palette.ts` 和 `styles.css` 的 `--ink-*`、`--marker-*` 一一对应）。读 `style` 只用 `css.ts` 的 `css()`（第 7 节）。
  - **粘贴保留来源的样子**（`paste.ts` 的 `addLook`，D-104）：字体、字号、颜色、突出显示、对齐、缩进都从 `style` 和旧的属性（`<font>`、`align`、`<center>`，`css.ts` 的 `addHints`）里读，再换成编辑器有的。
    - 字体取第一个本机有的（Word 写中文名，也认），都没有就用默认。用户自己的草稿和编辑器自己复制的可以是任何字体，因为可能是在别的电脑上写的。
    - **Ctrl+Shift+V 只粘贴文字**：Chromium 这时只给纯文字，`browser_accelerator_keys(false)` 不影响它（2026-12-24 用真实按键测过）。纯文字跟随光标处的字体等格式。选中文字后粘贴网址是加链接，按着 Shift 时不是。
    - 清洗后的结果用 `data-*` 属性交给编辑器，不用 `style`：编辑器解析带 `style` 的 HTML 时，CSP 每次都会报一条。
    - 颜色换成色相最接近的那一种（`palette.ts`，用 OKLCH 算）；黑、白、近黑的正文色算没有颜色，灰的算灰色。背景只认行内元素的，整块的背景属于网页；白、灰、深色的不要。
    - 元素写明的样子代替外面的，即使它是我们没有的（红段落里的黑字是黑的）。对齐和缩进会传给里面的段落。
    - Gmail 没有段落，都是 `div`，有对齐或缩进时换成 `p`；它用没有边线的 `blockquote` 缩进，不算引用。列表里的段落不要边距。
  - 正文在屏幕上的字体、字号、行高和发出去的一样：`Compose.tsx` 按设置写 `--compose-font`、`--compose-size`。窗口得到焦点时重新读设置。
  - 可选的字体由命令 `query_fonts`（`src-tauri/src/fonts.rs`）给出：系统里的全部字体，去掉图标、符号、表情和没有文字的。每次打开窗口都重新读，刚装的也有（本机 186 种，约 0.25 秒，不挡界面）。名字必须是页面能找到的，Windows 上有测试检查。最近用过的 10 种存在 `localStorage`（`recentFonts`）。
  - 编辑器是 TipTap，能用的内容都在 `extensions.ts` 里。`injectCSS` 必须是 `false`，样式在 `styles.css`。只有“- ”和“1. ”会自动变成列表，其他 Markdown 写法不转换。
  - 图片在 HTML 里写成 `<img src="cid:<32 位十六进制 ID>">`，这个 ID 以后就是 Content-ID；屏幕上由 node view 换成 `draft:` 地址。单张最多 10 MB，合计只受整封邮件的上限限制。宽于 640 像素的按 640 显示，原图不变。从正文里删掉的图片要留到关窗，因为可以撤销。
  - 组字期间不能改文档：按钮的操作和插入图片都经过 `afterComposition`。地址栏在组字结束后才看有没有分隔符。
- **发件箱**（`components/outbox.tsx`）在主窗口的提示条里（15.13），只在有内容时出现。顺利的邮件几秒内就发完，所以等待和正在发送的超过 3 秒才显示。“重发”要点两下，先说明收件人可能收到两封。
- **设置**（`components/settings-dialog.tsx`）：左下角的按钮或 Ctrl+, 打开，从底下升起（15.14），分成外观、写信、账户、邮件图片、通知、后台运行、更新、主密码、日志九组，改了立即生效。以后的设置加一个 `Group`，里面用 `Row`、`Check`（`setting-rows.tsx`）。Rust 要用的设置存在数据库（引擎的 `preferences.rs`，新加的字段要有默认值），开机启动只问系统，外观仍在 `localStorage`。
- 快捷键在 `shortcuts.ts` 的一张表里，帮助窗口也从这张表生成。输入框里只响应 F6、设置和搜索（`shortcuts.ts` 里的 `inFields`）；输入法组字时和弹窗打开时都不响应，正在退场的弹窗不算打开。
- 主题是 `<html>` 上的 `dark` 类，在第一次渲染前设置，避免深色时先闪白。颜色、字体、圆角和焦点框在 `styles.css`，动画只用 `motion.ts`，基础组件在 `components/ui/`，规则见第 15 节。

**后台运行**（`apps/desktop/src-tauri/src/`，D-57、D-65 到 D-69）

- **关窗**：最后一个窗口关掉后，WebView 全部销毁，进程和引擎留着（`main.rs` 拦下 `ExitRequested`）。2026-12-23 在 debug 构建上，私有内存从 411 MB 降到 18 MB，没有 WebView2 进程。重新打开时窗口是新的，从收件箱开始。
- **托盘**（`tray.rs`）：左键打开主窗口，右键菜单有打开、写信、退出；macOS 上左键也是菜单。Linux 用 `linux-ksni`，不依赖 libappindicator。托盘菜单和通知的文字在 `language.rs`，主窗口用 `action_use_language` 告诉 Rust 现在的语言，存在数据目录的 `language` 文件里，没有窗口、数据库还没解锁时也能用。
- **看不见托盘时**：Linux 上先问 `org.kde.StatusNotifierWatcher` 有没有地方显示图标（GNOME 默认没有）。没有的话，关掉最后一个窗口就按退出处理；用 `--background` 启动时等 20 秒，还没有就打开窗口。
- **单实例**（`instance.rs`）：数据目录里的 `instance.lock` 只能有一个进程锁住，进程结束时系统自动放开。拿到锁的在本机回环地址上监听一个随机端口，把端口和一个随机串写进 `instance.address`；后启动的凭它请对方打开窗口，然后自己结束。对方正在退出时就等它放开锁，最多 40 秒。不同数据目录互不影响。`mail-cli` 不受限制。
- **锁定时**（`gate.rs`）：有主密码时，启动后没有 `Api`，需要它的命令都返回错误，也不收发邮件。主窗口问 `query_protection`，只显示 `components/lock.tsx`；托盘提示写着已锁定，菜单只有打开和退出；退出立即结束。用 `--background` 启动时不弹窗口，发一条通知，点了打开解锁窗口；看不见托盘时照旧等 20 秒后打开窗口。`action_unlock` 成功后才打开数据库、启动引擎和新邮件通知，恢复托盘菜单，并发 `opened` 事件。没有手动锁定和闲置锁定，退出程序就是锁定。`mail-cli` 在终端里会问主密码，没有终端就报错。
- **启动参数**（`options.rs`）：`--background` 只显示托盘图标；`--data-dir <目录>` 和 `COLIMAIL_DATA_DIR` 一样。
- **开机启动**（`autostart.rs`，`auto-launch` 库）：Windows 写当前用户的 `Run` 键，带上 `--background` 和自选的数据目录；在任务管理器里被禁用时，界面显示为关。
- **退出**（`quit.rs`）：来自托盘、设置里的按钮，或没有托盘时关掉最后一个窗口。
  1. 请写信窗口存好并关闭，最多等 5 秒；有一个关不掉（存不了、文件没加完）就不退出，把它放到最前面。
  2. 还有没发出的邮件时：主窗口开着就直接问（`components/quit.tsx`）；没开就先等 5 秒，发不完再打开主窗口问。提问期间发完了自动结束。用户选“现在退出”时，正在发的那封最多再等 10 秒。失败和结果未知的不拦着退出。
  3. 关窗后还没传完的草稿最多等 10 秒，连不上服务器的账户不等，剩下的下次启动再传。等待期间用户重新打开窗口，就不退出了。
  4. 任何原因结束时（包括注销 Windows 和安装包请求退出）都在 `RunEvent::Exit` 里先删掉打开过的附件和崩溃转储，再停掉引擎、关闭数据库，最多 10 秒。

**出错时**（D-79、D-80）
- **页面出错**（`components/error-boundary.tsx`）：两种窗口的最外层各有一个错误边界，渲染或 effect 抛出异常时显示说明、“重新载入”和“导出日志”。边界不依赖它里面的任何东西。写信窗口在编辑器被销毁之前取出全部内容（`Compose.tsx` 的 `rescue`），存进草稿后才能重新载入；存不了就说明原因，每 3 秒再试。正在添加的文件会等它加完。这时要求关窗，存好后就关。连内容也取不出来时，停掉自动保存，免得用空的内容盖掉已存的草稿。
- 页面把错误报给日志（`page-errors.ts`）：错误类型、命令的错误代码和在自己脚本里的位置，不含错误信息，因为它可能引用页面上的内容；Rust 再检查一遍格式。每次载入最多报 20 次。事件处理函数里的异常不会让窗口空白，也会记下来。
- **数据打不开**（`startup.rs`）：`main.rs` 的 `set_up` 不再让程序直接结束，而是记下 `StartProblem`。主窗口先问 `query_start_problem`，有问题就只显示原因、数据目录、重试、导出日志和退出（`components/start-failed.tsx`）。不删除、不新建任何数据；`mail.db` 在而钥匙串里没有密钥时，绝不生成新密钥。重试是重新启动程序。托盘菜单和锁定时一样只有打开和退出，提示写着打不开；随系统启动时发一条通知，不弹窗口。
- 数据目录不能用，或者另一个进程占着它又 40 秒没有回应时，没有托盘图标，也不写日志，关掉窗口就退出。

**新邮件通知**
- **哪些算新邮件**（`mail-store` 的 `arrivals.rs`）：在保存邮件的同一个事务里判断。只看收件箱里 UID 比上次同步更高的邮件，首次同步、补历史和对账补拉的都不算。还要未读、不是草稿，而且时间不早于这个文件夹里见过的最新一封减 1 小时（`folders.arrived_until`），所以从别处移回来的旧邮件不算。
- 记在 `arrivals` 表里，一封只有一行。先标为已通知，再显示，所以强制结束进程最多丢一条通知，不会重复。取出时再去掉已读、已移走、已删除、和“已发送”里相同的，引擎再去掉发件人是用户自己任一账户的。
- **合并**（引擎的 `arrivals.rs`）：第一封到了以后等 3 秒，一起通知；两次通知至少隔 30 秒。程序没开时到的邮件，下次启动合成一条。关掉通知时照样取出，所以重新打开后不会补发。
- **显示**（`notifications.rs`）：一封时是发件人和主题；多封时是封数和最新的 3 封；可以选择只写封数。发件人能控制的文字先去掉控制字符并截短，再转义，不能加进图片或按钮。
- **Windows**：没有打包的程序必须有系统认识的 AppUserModelID 才能通知。安装包的开始菜单快捷方式会带上它；没安装时，程序启动时写注册表 `HKCU\Software\Classes\AppUserModelId\<应用标识>`（名称和图标）。直接用 WinRT 接口，因为要知道用户点了哪一条。点击只有进程还在时才有用，所以退出和启动时清掉旧通知。
- **Linux** 用 `notify-rust`，点击走 `default` 动作。**macOS** 上点击只会把程序带到前面并打开主窗口，没有实际测过。
- **点击**：Rust 记下目标并打开主窗口，页面用 `action_take_target` 取走（只取一次），再用 `query_position` 找到它在列表里的位置并选中（`mail-target.ts`）。合并的通知只打开收件箱。

## 9. 与 v1 共存

开发和测试期间绝不能碰 v1 用户数据。只有正式版会删掉它，见下面“删掉 v1 的数据”（D-109），所以**不要用正式版的标识启动程序而不指定数据目录**，除非就是要这样做。桌面版默认用系统应用数据目录下以应用标识命名的目录，可以用 `COLIMAIL_DATA_DIR` 换成别的目录（例如 `mail-cli` 用的那个）；连测试服务器时用 `COLIMAIL_TRUST` 指定要额外信任的证书。桌面版还可以用启动参数 `--data-dir`。数据目录由调用方传给引擎，引擎内部不写死路径。`mail-cli` 必须用 `--data-dir` 或环境变量 `COLIMAIL_DATA_DIR` 指定目录，没有默认值，而且总是用开发版的钥匙串；开发时用仓库里已忽略的 `.dev-data/`。

| | v1 | v2 开发版 | v2 正式版 |
|---|---|---|---|
| 应用标识 | `com.jiong.colimail` | `com.jiong.colimail.v2dev` | `com.colimail.desktop` |
| 产品名 / 程序 | `Colimail` / `colimail` | `Colimail v2 Dev` / `colimail-desktop` | `Colimail` / `colimail` |
| 数据目录 | `ProjectDirs("com", "Colimail", "Colimail")` | 以标识命名的目录 | 以标识命名的目录 |
| 日志目录 | `ProjectDirs("", "", "Colimail")` | 数据目录下的 `logs/` | 同左 |
| WebView 的数据 | 本地应用数据目录下以标识命名的目录 | 同左，标识不同 | 同左，标识不同 |
| 钥匙串服务名 | `com.colimail.app`、`com.colimail.app.auth`、`com.colimail.app.wallet` | `com.colimail.v2dev` | `com.colimail.desktop` |
| 深链接协议 | `colimail://` | 不注册，否则会抢走 v1 的注册 | 不注册 |
| 自动更新 | 启用 | 不启用 | 启用（第 12 节） |
| 开发服务器端口 | 1420 | 1430 | 无 |
| 通知的 AppUserModelID | 应用标识 | 应用标识，启动时写入注册表 | 同左，快捷方式也带上 |
| 开机启动项 | 无 | `Colimail v2 Dev`，默认没有 | `Colimail`，默认没有 |
| 安装目录和注册表 | `Software\jiong\Colimail`、卸载项 `Colimail` | 不安装 | 和 v1 相同，这样才能替换它 |

- 钥匙串条目名以数据目录的随机 ID（`profile-id` 文件）开头，多个数据目录互不覆盖。
- 两个版本的标识和钥匙串服务名在引擎的 `edition.rs`，程序按标识判断自己是哪一个（D-84）。

**删掉 v1 的数据**（D-109；`mail-store` 的 `version_one.rs` 和桌面版的 `version_one.rs`）：数据打开以后（有主密码时是解锁以后）在后台做，每次启动都看一遍，没有东西时只查几个名字。

| 是什么 | Windows | macOS（`~/Library` 下） | Linux（`~/.local/share` 下） |
|---|---|---|---|
| 数据库 `colimail.db` | `%APPDATA%\Colimail\Colimail\data` | `Application Support/com.Colimail.Colimail` | `colimail` |
| 日志 `logs/colimail.*.log`，导出的 `colimail_logs_*.zip` | `%APPDATA%\Colimail\data` | `Application Support/Colimail` | `colimail` |
| 界面的数据，整个删掉 | `%LOCALAPPDATA%\com.jiong.colimail` | `WebKit`、`Caches`、`HTTPStorages`、`Preferences`、`Saved Application State`、`Application Support` 里以标识命名的 | `com.jiong.colimail` |
| 深链接 | `HKCU\Software\Classes\colimail`，写着 v1 标识的才删 | 在程序里，没有别的 | `applications/colimail-handler.desktop` |
| 系统通知中心里的通知 | 用 v1 的标识清掉 | 不处理 | 不处理 |

- 钥匙串条目：`com.colimail.app` 下每个账户的 `<哈希>:pwd`、`:at`、`:rt`（长的分成 `:count` 和 `:chunk<n>`）、`:exp`、`:email`，哈希由地址算出；`com.colimail.app.auth` 的 `cmvh_config`；`com.colimail.app.wallet` 的 `active_session`。
- 只认上面的路径和名字，目录里别人的文件留着，空目录删掉。Linux 上 v2 的程序也叫 `colimail`，WebKit 可能用同名的目录，所以不能整个删。从系统目录往下的每一层都必须是真正的目录，是链接（包括 Windows 的 junction）就不碰。系统目录本身可以在链接后面（家目录移到了别的盘，或有的 Linux 上的 `/home`），所以打开数据库前先求出它的真实路径：`SQLITE_OPEN_NOFOLLOW` 会拒绝路径里任何一处链接。
- 次序：先独占打开数据库，被占用说明 v1 还在运行，这次什么都不做；然后删文件；再按数据库里的地址删钥匙串条目；最后处理数据库。任何一步中断，下次启动都能接着做。
- 有草稿时数据库只留 `drafts` 表，再问用户（`components/old-drafts.tsx`，`query_old_drafts`、`action_decide_old_drafts`）。删除就删掉文件，保留就改名为 `colimail-1-drafts.db`，两种以后都不再问；没有回答就关掉，下次打开窗口再问。数据库读不出来时也问，因为不知道里面有没有草稿。
- 已知的缺口：数据库已经没了或者读不出来时，不知道账户地址，钥匙串条目会留下；在 v1 里删掉的账户可能留下几段旧令牌；用户用链接改过位置的不删；Linux 的 `mimeapps.list` 里可能留一行指向不存在的文件，没有影响。
- 指定了数据目录（`--data-dir` 或 `COLIMAIL_DATA_DIR`）时不做。**开发版从不做**，除非用 `COLIMAIL_TRIAL_VERSION_1=<绝对路径>` 指定一个假的用户目录（里面的 `data` 当作 `%APPDATA%`，`local` 当作 `%LOCALAPPDATA%`），这时也不碰钥匙串和注册表。正式版不认这个变量。

**把开发版的数据交给正式版**（D-85，引擎的 `transfer.rs`）：`mail-cli copy-to-release <正式版的数据目录>`。先占住源目录的锁，把文件复制到旁边的 `<目录>.unfinished`，再复制钥匙串条目，最后改名，所以中途结束不会留下看似完整的副本。源数据只读，正在使用时拒绝；目标已有内容时也拒绝。日志、附件的临时副本和锁文件不复制。有主密码时在终端里问。

用户的数据在发布时这样切换。要在用户自己的终端里做，不能在 Claude 桌面应用里，否则写进 `%APPDATA%` 的内容只有那个应用看得见：
1. 在开发版的设置里关掉“开机启动”，然后从托盘退出，确认没有 `colimail-desktop` 和 `mail-cli` 进程。
2. 正式版还没启动过。启动过的话，先退出，把 `%APPDATA%\com.colimail.desktop` 改名留着。
3. `cargo run --release -p mail-cli -- --data-dir .dev-data/real copy-to-release "$env:APPDATA\com.colimail.desktop"`（PowerShell，在仓库根目录）。
4. 打开正式版，确认三个账户都在、状态是“已是最新”、草稿和发件箱没有少，需要的话重新打开“开机启动”。
5. 之后只用其中一个。两份各自保存令牌和草稿，同时用会互相替换服务器上的草稿。过几天没有问题，再由用户决定删除 `.dev-data/real`、备份和 `com.colimail.v2dev` 的钥匙串条目。

正式版里的 OAuth 客户端必须和现在用的是同一个，否则令牌刷新会失败，要重新登录。CI 的 secret `OAUTH_CREDENTIALS_JSON` 要和本机的 `oauth2_credentials.json` 一致。

OAuth 凭据沿用 v1 的格式（`apps/desktop/oauth2_credentials.json.example`），运行时用环境变量 `COLIMAIL_OAUTH_CREDENTIALS` 指定文件路径；正式版在构建时用 `COLIMAIL_BUNDLED_OAUTH_CREDENTIALS` 指定，由 `build.rs` 编进程序（D-86），两者都有时以运行时的为准。v1 回调地址是 `http://localhost:8765/callback`；能否改用随机端口取决于云端客户端类型，目前沿用固定端口。`client_secret` 可以省略。

## 10. 钱包功能（阶段 6）

- 放在独立窗口和独立的 Tauri capability 里。用户启用前，不加载 Web3 代码，不发链上请求。
- 待签名内容由 Rust 生成，钱包只负责签名；验签也在 Rust 本地完成。避免 v1 那样两边各写一份。
- 沿用现有格式：EIP-712 `Email(string subject,string from,string to,uint256 timestamp)`，链 ID 421614。规范在同级仓库 `../colimail-cmvh/docs/RFC-CMVH-0001.md`，参考实现在标签 `v1.0.2` 的 `src-tauri/src/cmvh/`。
- **正文按规范不参与签名**，界面必须写明“只验证了发件人、收件人、主题和时间，不包含正文”。

## 11. 测试

| 层 | 方法 |
|---|---|
| 解析、清洗、切词 | 单元测试加样本库，随机输入不能 panic |
| 存储 | 临时加密库 |
| 协议和同步 | Docker 里的 Dovecot；另写可编程的假服务器，模拟断线、慢响应、异常返回 |
| 前端 | Vitest，只测逻辑和关键组件 |
| 端到端 | `mail-cli` 长测；发布前按下面的“桌面冒烟测试”在构建版上走一遍 |

**两种测试服务器**（`crates/mail-test-server`）
- `FakeServer`：在测试进程里运行，默认测试就会用到。答案取决于连接的（例如当前打开的文件夹）用 `current_connection` 区分，引擎会同时用几条连接。测试指定每条命令怎么回应（断线、卡住、BYE、异常返回）。它只有一个空邮箱，`FETCH` 等内容由测试自己写。
- 测试不能靠“等一小段时间”：机器慢时，该发生的还没发生，不该发生的也可能只是还没轮到。等条件成立用带上限的轮询；要证明“不会很快重试”，就等另一件会不停重试的事发生几次（`tasks.rs` 的 `add_restless` 和 `others_had_time`），或者等一件排在它后面的事做完。
- **时限也不能靠机器快**：测试里默认用程序真正的时限。要测超时的，等服务器停住（`is_waiting`）再用 `give_up` 或 `pass_time` 拨快 tokio 的时钟（D-91），所以又快又和机器无关。有数据库线程在工作的引擎测试不能拨时钟，只在需要的测试里把某一个时限改短，并且写明为什么偶尔误触发也没关系（`tasks.rs` 的 `hurry`、`support/outbox.rs` 的 `limits`）。
- `FakeSmtp`：进程内的发信服务器，收下邮件并记下来（`accepted`），可以指定在哪一步怎样出错（`fail`：断线、不回答、延迟、4xx、5xx、收下后回答丢失）和拒绝哪些收件人。发送的测试以它收下的次数为准。
- `Dovecot`：容器里的真实服务器，凡是取决于服务器真实行为的都用它测。`full` 支持全部扩展；`limited` 没有 CONDSTORE、IDLE、MOVE、UIDPLUS。任意用户名都能登录，每个测试用新用户，互不影响。
- 连接 Dovecot 的测试放在各 crate 的 `tests/dovecot.rs`，标 `#[ignore]`，CI 按这个文件名挑选。
- `RawClient` 不经过被测代码直接发命令，用来模拟另一个邮件程序改动邮箱。
- 两种服务器都只接受 TLS 登录，证书是临时生成的，所以 P1-3 的连接层要允许测试额外信任一个根证书。

**CI**（`.github/workflows/v2.yml`，D-118）
- 三类任务并行：`frontend`（类型检查和 Vitest，三个系统）、`rust`（格式、Clippy、全部 Rust 测试，三个系统）、`dovecot`（只有 Linux，仍用 `cargo test`，因为共用一台测试服务器）。
- Rust 测试用 `cargo nextest`：每个测试是单独的进程，不分测试程序，同时跑 8 个。本机照旧用 `cargo test`，两种方式都要能通过。所以测试不能靠同一程序里的别的测试先做了什么，一个进程第一次用 SQLite 时也可能正好有几个线程一起打开数据库。
- 不自动重试。偶尔失败的要找出原因；确实怕挤的，用 nextest 的 test group 限制并写明原因（现在没有）。nextest 不跑文档测试，由 `cargo test --doc` 补上（现在一个也没有）。
- 编译时不带调试信息，缓存和编译时间都少一半左右。失败的测试照样显示文件和行号，只是调用栈没有行号。
- Windows 的临时目录和 `CARGO_HOME` 在 `D:` 上：`C:` 每次落盘要 2 到 3 毫秒，`D:` 是 0.1 到 0.2 毫秒，而测试里全是小事务；`C:` 还会生成 8.3 短文件名，让 `aws-lc-sys` 每次都重新编译。
- 缓存只在推送到 `main` 时保存，其他分支和 PR 只读。一代约 2.2 GB（Windows 0.66、Linux 0.64、macOS 0.52、Dovecot 0.34），`Cargo.lock`、任一 `Cargo.toml`、Rust 版本或 `CARGO_*` 变量变了才有新的一代，超过 10 GB 时 GitHub 先删最久没用的。

**CodeQL**（`.github/workflows/codeql.yml`，D-120）
- 推送、PR、每周一和手动时检查 Rust、TypeScript 和工作流，结果在 GitHub 仓库的 Security 页。有发现时流程照样通过，所以要自己去看。每周的定时只在默认分支上运行。
- 改了工作流，用 `actionlint` 和 `uvx zizmor --offline .github/workflows` 检查。`actionlint` 不用安装：`docker run --rm --network none -v "<仓库>/.github:/repo/.github:ro" -w /repo rhysd/actionlint:1.7.12 .github/workflows/*.yml`（PowerShell 不展开 `*`，要写出文件名）。
- action 一律写提交，后面注释版本；检出时加 `persist-credentials: false`。

**大邮箱基准**（`crates/mail-store/benches/large_mailbox.rs`）

```sh
cargo bench -p mail-store --bench large_mailbox -- <空目录的绝对路径>
```

相对路径会落在 `crates/mail-store/` 下，那里不在 `.gitignore` 里。

造 50 万封邮件（两个账户，其中一个像 Gmail 那样一封信在多个文件夹里），10 万封有正文，词频接近真实语言。首次生成约 5 分钟，之后重用；改了表结构、索引或这个程序要删掉目录重来。不达标时退出码为 1。CI 不跑它。

2026-12-21 的结果（P2-7 之后；Core Ultra 7 265K，48 GB 内存，NVMe，Windows 11）：

| 操作 | p95 | 目标 |
|---|---|---|
| 列表按位置取 50 封（含总数）：顺序翻 / 任意位置 / 最后一页（P2-3） | 0.3 ms / 16 ms / 17 ms | 50 ms |
| 两个文件夹合并，共 50 万封（统一收件箱的最坏情况）：同上 | 0.4 ms / 36 ms / 40 ms，同步时 41 ms | 50 ms |
| 同样的 50 万封按会话列出（平均每个会话 2 封） | 2 ms / 20 ms / 23 ms | 50 ms |
| 搜索并取第一页的行，14 类查询合计 | 119 ms | 300 ms |
| 其中：单字 / 单字母 | 57 ms / 43 ms | |
| 其中：每封邮件都命中的词 | 142 ms，同步时 121 ms | |
| 一次保存 500 封新邮件，同时有列表和搜索在读 | 227 ms（会话归组之前 181 ms，P1-10 时 86 ms） | |
| 写信时补全地址，10 万个地址（P5-29，2026-12-24）：一个字母 / 名字或地址 / 没有结果 / 只写服务商 | 5 ms / 26 ms / 26 ms / 45 ms，同步时测的，合计 43 ms | 50 ms |
| 选出下一封要预下载的邮件，10 万封已下载（P2-10，2026-12-22 重跑，其他各项没有变慢） | 5 ms | |

数据库约 1 GB。测的是文件已在系统缓存里的情况，没测刚开机、机械硬盘和低配电脑。

P2-3 改成按位置分页后，保存变慢的原因已拆开测过：每页都 `count(*)` 一次（50 万封约 20 ms）时，同步时保存的 p95 是 722 ms；去掉计数后是 133 ms，剩下的来自远处 OFFSET 的读和写争用。所以总数改由触发器存在 `folders.message_count`（迁移 0008），读它只要 14 µs，代价是每存一封多一次更新，合计 176 ms。保存在后台，界面不等它。

2026-12-24（P5-29 之后）重跑：列表 31 ms，搜索 107 ms。数地址让每批 500 封的保存中位数从 49 ms 变成 71 ms，p95 136 ms（之前 233 ms，这个数每次差别很大）；一口气写完 50 万封从 89 秒变成约 115 到 125 秒，同步受网络限制，感觉不到。读取一刻不停时，数据库的日志文件会涨到一两 GB，有空隙后缩回来，和地址无关。

2026-12-23（P4-5 之后）重跑，各项没有变慢：列表最慢 39 ms，搜索合计 110 ms，同时有读时保存 500 封 222 ms。

2026-12-23（P5-7）再跑，和阶段 4 的代码（`be18ba8`）各用自己的数据、交替各测两次，没有变慢。当时电脑上开着游戏（CPU 占用约 10%），所以两边都有起伏，只跑一次会误以为慢了两成：

| p95 | 阶段 4 | 阶段 5 |
|---|---|---|
| 列表最慢的一项（两个文件夹合并的最后一页） | 41 / 49 ms | 50 / 43 ms |
| 搜索合计 | 116 / 87 ms | 87 / 85 ms |
| 同时有读时保存 500 封 | 236 / 132 ms | 128 / 90 ms |

**启动和内存**（P5-7，2026-12-23；同一台电脑，正式构建配置编译的开发版，三个真实账户约 8800 封，数据在机械硬盘上，程序不是开机后第一次启动，窗口在隐藏桌面上，连续启动 5 次）：从创建进程到第一次画出内容和邮件列表，中位数 0.47 秒，最慢 0.59 秒。窗口打开 20 秒后共 7 个进程，私有内存 282 MB（工作集 447 MB）；关窗 20 秒后只剩 1 个进程，19 MB（工作集 59 MB）。没测刚开机后的第一次启动。

2026-12-24（P5-22）比较界面改版前（`064a6f4`）和改版后，两边都是正式构建配置编译的开发版，各用一份同样的虚构数据（三个账户约 730 封，连着 Dovecot，在 NVMe 上），先各启动一次，再交替各测 5 次（`tools/p5.mjs`）。中位数：

| | 改版前 | 改版后 | 倍数 |
|---|---|---|---|
| 从创建进程到第一次画出内容 | 276 ms | 274 ms | 0.99 |
| 到列表里有邮件 | 442 ms | 455 ms | 1.03 |
| 窗口打开 20 秒后的私有内存（7 个进程） | 279 MB | 316 MB | 1.13 |
| 再打开一个 500 封的会话 6 秒后 | 399 MB | 348 MB | 0.87 |

标准是启动和私有内存不超过 1.15 倍。没有查多出来的 37 MB 用在哪里。

**语句缓存**（`store.rs` 的 `STATEMENTS`）：每个连接留 256 条编译好的语句，要比 `mail-store` 里用 `prepare_cached` 的地方多。`rusqlite` 默认只留 16 条，P4-2 和 P4-4 给保存邮件加了几条查询后放不下，每封邮件都要重新编译全部语句，保存 500 封从 65 ms 变成 232 ms（debug 构建），改大后是 85 ms。

**界面的大邮箱实测**（P2-3，P5-13 重跑）：`mail-cli fill <账户 ID> --count 500000` 往一个本地文件夹里写假邮件，约 1 分钟。账户的服务器要连不上（例如端口 9），否则同步会删掉服务器上没有的文件夹。然后用这个数据目录启动构建版，经 DevTools 协议滚动和计时：滚轮用 `Input.dispatchMouseEvent` 的 `mouseWheel`（`deltaY` 120，每帧一次，共 300 次），同时在页面里用 `requestAnimationFrame` 记帧间隔；跳转是直接设列表的 `scrollTop` 为随机位置，等到那一屏的行都不是占位行，记用时，做 50 次；远跳是每帧换一个随机位置，共 2000 次；内存先 `HeapProfiler.collectGarbage` 再读 `Runtime.getHeapUsage`。2026-12-20 在 Windows 的 debug 构建（SQLite 未优化）上，测的时候总数还是每页现数（迁移 0008 之前），所以跳转的时间偏高：

| 操作 | 结果 |
|---|---|
| 滚轮连续滚 300 下 | 帧时间 p95 6.4 ms，最长 37.5 ms，没有超过 50 ms 的帧 |
| 随机跳到任意位置，到真实的行出现 | p95 146 ms（含 60 ms 停顿判断） |
| 2000 次快速远跳（模拟拖滚动条）之后 | 停下 119 ms 后显示，JS 堆 3.3 MB，与刚打开时的 2.5 MB 相近 |
| Ctrl+A 选中 50 万封 | 374 ms，JS 堆 8.3 MB |

2026-12-23（P5-13）用同一台电脑、同样的 debug 构建、同一份数据重跑，改动前（`0f1beca`）和改动后交替各三次，按邮件和按会话列出各测一遍。每格是三次运行、两种列法的范围：

| 操作 | 改动前 | 改动后 |
|---|---|---|
| 滚轮连续滚 300 下，帧时间 p95 / 最长 | 6.3 到 6.4 ms / 43.7 到 56.2 ms | 6.3 ms / 6.5 到 18.8 ms |
| 这 300 下里脚本用的时间 | 558 到 673 ms | 259 到 317 ms |
| 随机跳到任意位置 p95 | 102 到 116 ms | 102 到 121 ms |
| 2000 次快速远跳之后显示 / JS 堆 | 83 到 93 ms / 4.1 MB | 87 到 99 ms / 4.1 MB |
| Ctrl+A 选中 50 万封 / JS 堆 | 376 到 408 ms / 9.1 MB | 377 到 407 ms / 9.1 MB |

滚动变快，是因为行的内容用了 `memo`，滚动时只改位置。Ctrl+A 和内存比 2026-12-20 的表略高（3.2、4.1、9.1 MB 对 2.5、3.3、8.3 MB），改动前就这样，不是 P5-13 引起的。搜索到 1 万封以上时，说明是“只显示最新的 10,000 封”。

2026-12-24（P5-22）重跑，因为 P5-16 改了总数的算法，P5-17 改了列表的布局。改动前是 `73801b4`，每格是两次运行、两种列法的范围：

| 操作 | 改动前 | 改动后 |
|---|---|---|
| 滚轮连续滚 300 下，帧时间 p95 / 最长 | 8.1 到 8.2 ms / 8.6 到 23.6 ms | 8.2 ms / 8.8 到 16.1 ms |
| 这 300 下里脚本用的时间 | 220 到 225 ms | 221 到 229 ms |
| 随机跳到任意位置 p95 | 102 到 110 ms | 102 到 112 ms |
| 2000 次快速远跳之后显示 / JS 堆 | 83 到 92 ms / 4.1 MB | 84 到 92 ms / 4.1 MB |
| Ctrl+A 选中 50 万封 / JS 堆 | 350 到 365 ms / 9.2 到 9.3 MB | 347 到 363 ms / 9.2 MB |

没有变慢。帧时间的 p95 比上一张表的 6.3 高，改动前的程序现在也一样，所以是当时电脑的情况不同，不同日子的帧时间不能直接比。造数据用优化过的 `mail-cli`，并且放在 NVMe 上，约 40 秒；debug 版加机械硬盘要慢得多。

**对账和长测**（`crates/mail-cli`）
- `mail-cli audit <账户 ID>`：另开一条连接，逐个文件夹比对 UID 和标记，只读。桌面版开着时也能用。还没发出的本地改动不算差异，单独报告数量；要确认改动已到服务器，两者都要看。
- `mail-cli soak --log <目录>`：让引擎一直运行，默认 12 小时，每 30 分钟对账一次，记下还有多少封没下载正文，并读取每个账户最多 25 封没读过的邮件（没下载的先下载）。不能和桌面版同时用一个数据目录。
- 差异持续 25 分钟以上才算问题，因为引擎每 10 分钟才检查一遍所有文件夹；没有 CONDSTORE 的服务器上，标记放宽到 7 小时。断网或休眠期间不计时。
- 日志是 JSON 行，只有编号、数量和错误代码，没有地址、主题、文件夹名和服务器原文。
- 默认不写服务器。加 `--feed` 后，每次对账往每个账户的 `Colimail-Test` 追加一封测试邮件；`mail-cli seed` 一次追加多封。两者都不修改、不删除邮件。

**安全规则和对应的测试**（P5-7 逐条核对过；改动这些地方时先跑它们）

| 规则 | 由什么保证 |
|---|---|
| `crates/` 不依赖 Tauri | `updates_tests.rs` 的 `the_engine_does_not_know_tauri` |
| 界面不等服务器 | 命令只调用 `Api`，它只读写本地库；断网时的改动见 `tasks.rs` 的 `changes_without_a_connection_are_sent_later` 等 |
| 游标和数据在同一个事务里 | `sync.rs` 的 `interrupted_sync_continues_without_losing_anything`、`general_failure_does_not_move_the_cursor`、`interrupted_flag_changes_are_fetched_again` |
| 序号不当作 UID，两者都不给界面（V1 bug 2） | `idle` 只返回有没有变化；`imap.rs` 的 `fetched_messages_are_matched_by_uid`；`bindings.rs` 检查界面类型里没有 UID、序号、密码和令牌 |
| 空文件夹收得到新邮件（V1 bug 1） | `sync.rs` 的 `folder_that_was_empty_receives_new_messages` |
| UIDVALIDITY 变化后清掉旧缓存（V1 bug 3） | `sync.rs` 的 `new_uid_validity_starts_the_folder_over` |
| 邮件里没有脚本，页面没有多余的权限 | `message_view.rs` 的 `pages_get_no_permissions`、`App.test.tsx` 和 `Compose.test.tsx` 检查 `sandbox`、`updates_tests.rs` 的 `pages_have_no_more_rights_than_they_need`（capability 和 CSP）、`mail-render` 的样本库 |
| 密码、令牌、内容不进日志 | `privacy.rs`、各 crate 的 `logs.rs`、`outbox_logs.rs`、`mail-log` 的测试 |
| 结果未知的邮件不自动重发 | `outbox.rs` 的 `whatever_fails_a_message_is_never_sent_twice`、`nothing_is_lost_or_sent_twice_if_the_process_is_killed` |
| 不碰 v1 的数据，两个版本互不影响 | `edition.rs` 的 `editions_share_nothing_with_each_other_or_with_v1` |
| Gmail 和 Outlook 不收密码；没有 TLS 就不发密码 | `accounts.rs` 的 `gmail_and_outlook_refuse_passwords`、`smtp.rs` 的 `the_password_is_never_sent_without_tls`、`imap.rs` 的 `starttls_comes_before_the_login_or_there_is_none` |
| 登录回调只认自己的 `state`，新的刷新令牌会保存 | `mail-proto` 的 `only_the_matching_callback_ends_the_wait`、`accounts.rs` 的 `expiring_tokens_are_refreshed_and_saved` |
| 更新只装签给这个版本的文件，不能降级 | `updates_tests.rs` 的 `only_newer_versions_with_the_right_signature_are_accepted` |
| 页面的标题和地址里没有邮件的内容 | `style-rules.test.ts` 的 `no page changes its title or its address`，`mail-render` 的 `messages_have_no_title` |
| 浏览器不记用户输入的内容，不上传崩溃转储 | `web_data.rs` 的 `every_window_is_opened_here`、`webview2` 的 `crashes_are_kept_and_addresses_not_checked`、`crashes_are_written_where_they_are_deleted` |
| 走代理的图片不在本机解析域名，代理也不能用来访问内网 | `pictures.rs` 的 `names_are_not_looked_up_for_a_proxy`、`the_proxy_of_the_system_is_asked_for_every_redirect`、`a_proxy_does_not_open_the_way_to_this_network` 等 |
| 代理无法确定或连不上时图片不加载，也不直连；Windows 不认识的代理不会被当作直连 | `pictures.rs` 的 `without_its_proxy_a_picture_is_not_loaded`、`pac_tests.rs`、桌面版 `proxies.rs` 的 `windows_runs_scripts_and_hides_nothing`（真的 WinHTTP） |
| 打开过的附件退出时删掉 | `files.rs` 的 `copies_are_deleted_when_the_application_ends_except_those_in_use` |
| 只有正式版删 v1 的数据，只删它的，不跟随链接 | 两个 `version_one.rs` 的 `everything_of_version_one_is_removed_and_nothing_else`、`links_are_not_followed`、`a_home_behind_a_link_is_cleaned_as_well`、`only_the_release_with_its_usual_data_touches_the_computer` 等 |
| 电脑上的其他用户看不到数据目录 | `data_dir.rs` 的 `others_cannot_look_into_the_directory`（Unix；Windows 靠上级目录的权限） |

依赖的漏洞用 `cargo audit`（仓库根目录）和 `npm audit`（`apps/desktop/`）查，前端的包有没有被换过用 `npm audit signatures` 查。它报“invalid attestation”时先重跑，2026-12-25 对 `happy-dom` 误报过一次。发布前要重查，因为新的公告随时会有。

**桌面冒烟测试**（发布前用正式构建的开发版走一遍，连 Dovecot 和本地发信服务器）：添加账户 → 同步 → 打开邮件 → 搜索 → 写信发送，“已发送”里恰好一封 → 关窗后只剩托盘，来新邮件仍能收到 → 设主密码 → 退出后锁定 → 输错、输对密码 → 退出后没有 `-wal` 和残留进程；全程没有 CSP 报错。

**真实账户规则：** 默认测试不连接真实账户。需要时由用户明确同意；写操作只在专用文件夹 `Colimail-Test` 内进行，只给用户指定的地址发信。凭据由用户自己输入或配置，不出现在对话、日志和提交里。

**在构建版里测试（Windows）**
- 用 `npm run tauri build -- --debug` 构建，加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333 --disable-features=CalculateNativeWinOcclusion"` 启动（不关遮挡检测时截图会卡住），用 DevTools 协议检查页面和调用命令。连着跑几次时，给每次设不同的 `WEBVIEW2_USER_DATA_FOLDER` 和端口。主窗口的标题是 `Colimail v2 Dev`，语言存在 WebView 的数据目录里，换目录会变回系统语言。主窗口的地址是 `http://tauri.localhost/`，写信窗口是 `…/compose.html`，按前缀找会认错。
- **会碰剪贴板的都要在单独的窗口站里测**：剪贴板属于窗口站，隐藏桌面和用户共用一个。没有名字的窗口站按登录会话取名，所以几个程序会共用同一个，也共用它的剪贴板，窗口靠各自的桌面分开。程序在那里不会退出（旧构建也一样，原因没查），测退出要用隐藏桌面。
- 右键：`Input.dispatchMouseEvent` 和发给 `Chrome_WidgetWin_1` 的真实消息（`WM_RBUTTONDOWN`、`WM_RBUTTONUP`）都会触发 `ContextMenuRequested`。在已选中的字上再拖会变成拖放，不会重新选。不要发真实的 F10，程序会卡住，用 DevTools 的按键代替。
- 用户可能正在用电脑：用 `CreateDesktop` 建一个隐藏桌面，在 `STARTUPINFO.lpDesktop` 里指定它来启动程序（先让另一个进程一直留在那个桌面上，否则偶尔会一启动就退出），窗口就不会出现在屏幕上、也不抢焦点，DevTools 照常能用。那里没有任务栏，托盘图标点不了，菜单项可以给 `tray_icon_app` 窗口发 `WM_COMMAND`（没换过语言时，打开、退出、写信是 1000 到 1002，每换一次加 3；锁定时打开、退出是 1000 和 1001，解锁后打开是 1002）；菜单弹不出来，但枚举 `HMENU` 可以读到它的文字。
- Claude 桌面应用里启动的程序写 `HKCU` 只写进私有副本，通知和启动项要从终端面板启动程序来测。横幅可以用 UI Automation 点（`FlexibleToastView`），要等它停稳约 1.5 秒；全屏游戏时不弹。
- Dovecot 偶尔会漏报 IDLE：邮件恰好在它让连接休眠的那一刻到达时，要到下一封才通知。
- 断网用一个 TCP 代理转发到 Dovecot 来模拟，账户用 `mail-cli account add` 添加，要设 `COLIMAIL_TRUST`。Dovecot 容器不提供 SMTP；P4-4 和 P4-5 用一个临时的 Node 脚本收信并投进 Dovecot 的收件箱，证书用 `tests/dovecot/certs/server.pem`。
- 让窗口渲染出错：伪造 `query_accounts` 返回 `[null]`，写信窗口里再用 `action_rename_account` 触发刷新。
- 伪造命令的返回值用 `Fetch.enable` 拦截 `http://ipc.localhost/<命令名>`，只拦 POST，OPTIONS 要放行。关窗要给窗口发 `WM_CLOSE` 才会走页面的保存流程；页面自己调用命令关窗后，那个页面的 DevTools 请求不会再有回应，不要等。
- 拖文件用 `Input.dispatchDragEvent`，`data.files` 填真实路径，文件夹也行。系统的选文件窗口是属于本程序的 `#32770` 窗口：给里面 ID 为 1148 的输入框（另存时是 1001）发 `WM_SETTEXT`，再发 `WM_COMMAND` 1 确定。`cargo test` 可能把 `target/debug/colimail-desktop` 换成开发版，之后要重新构建。
- 查外连用 `--host-resolver-rules` 把域名指到自己的端口，加 `--log-net-log=<文件>` 查 DNS。`Log.enable` 会补发之前的日志，查 CSP 报错要先重新加载页面。鼠标事件的坐标是 CSS 像素（本机缩放 1.5）。
- 查 WebView 有没有记下不该记的：输入金丝雀字符串，**退出后**在数据目录和 WebView 目录的全部文件里按 UTF-8 和 UTF-16 搜索（开着时有些文件读不了）。让页面进程崩溃用 DevTools 的 `Page.crash`。会不会上传看 `EBWebView/Crashpad/settings.dat`：第 8 字节的最低位是“允许上传”，第 16 字节起的 8 字节是上次尝试上传的时间。不要用 P5-27 之前的构建做这个试验，它真的会上传。
- 注销和关机：给程序的全部窗口发 `WM_QUERYENDSESSION`、`WM_ENDSESSION`（`wParam` 为 1），和 Windows 做的一样。
- `mail-cli` 和桌面版每个新数据目录都会在钥匙串留下 `<profile-id>.data-key` 和各账户的条目，删目录时要用 `cmdkey /delete` 清理。

**在 WSL 里测试**
- WSL 里装了 Ubuntu 24.04（`wsl -d Ubuntu-24.04 -u dev`），有 Rust、WebKitGTK、Xvfb、xdotool；编译时把 `CARGO_TARGET_DIR` 设为 `~/target-v2`。P2-4 测 Linux 界面的做法：先在 Windows 上 `npm run build`，再 `cargo build --features tauri/custom-protocol`；设 `TAURI_WEBVIEW_AUTOMATION=true`，由 `WebKitWebDriver` 启动程序，鼠标用 `xdotool`，外连用 `strace -f -e trace=connect` 看。缺的包用 `apt-get download` 加 `dpkg -x` 解压。在 `unshare -rm` 里要换掉 `/proc/version` 和 `/proc/sys/kernel/osrelease`，否则 `open` 会认出 WSL。
- `E:` 是机械硬盘，基准要放在 `C:`（NVMe）上，否则和以前的结果不能比，造数据也慢得多。
- 在 Git Bash 里调用 `wsl` 时，命令里的 `/mnt/...` 会被改写，要设 `MSYS_NO_PATHCONV=1`。`/mnt/e` 上不能改文件权限，`tauri-build` 会失败，所以先把 `git ls-files -co --exclude-standard` 列出的文件和 `apps/desktop/dist` 复制到 WSL 自己的磁盘再编译。

## 12. 安装包、更新和发布

**构建**（在 `apps/desktop/`）：`npm run tauri build -- --config src-tauri/tauri.release.conf.json`。要设 `TAURI_SIGNING_PRIVATE_KEY`（更新签名的私钥，内容或路径）和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（可以是空的），以及 `COLIMAIL_BUNDLED_OAUTH_CREDENTIALS`。没有凭据也能构建，但不能添加 Gmail 和 Outlook 账户。结果在 `target/release/bundle/`。版本号只写在根目录的 `Cargo.toml`，MSI 只接受纯数字的版本。

**配置** `tauri.release.conf.json` 叠加在 `tauri.conf.json` 上。`updates_tests.rs` 检查标识、产品名、程序名、发布者和 UpgradeCode 没有被改动。

**Windows 安装包**：NSIS 装给当前用户，不需要管理员；MSI 装给所有用户，每次更新都要管理员同意。模板之外的步骤在 `src-tauri/installer/`：
- 覆盖安装前运行旧程序的 `--quit`，请它像用户选择退出那样结束，最多等 2 分钟；版本低于 2 的不运行，因为 v1 不认识这个参数，会启动起来。
- 卸载前运行 `--uninstall`：退出，再删掉开机启动项、任务管理器里的开关和通知的注册表键。更新时不删。邮件数据总是留着，NSIS 的界面上可以勾选一起删；钥匙串条目不会删。
- 从 v1 更新时，把快捷方式的 AppUserModelID 改成新的，删掉 v1 放在旁边的凭据文件。
- 这两个参数在创建 Tauri 之前处理（`main.rs` 的 `run`），不显示任何窗口，经 `instance.rs` 的回环连接通知正在运行的程序。

**Windows 安装程序的窗口**（`setup.exe`，D-123；颜色取自 15.3，文字按 15.2）
- `installer.nsi` 是 Tauri 模板的副本，改动处标着“Colimail”；`window.nsh` 是窗口，`strings.nsh` 是中英文文字，`logo.png` 是去掉白底的图标。语言跟随 Windows，不是中文就用英文。卸载程序仍是标准窗口。
- **升级 Tauri CLI 以后**，`updates_tests.rs` 的 `the_installer_fits_the_installed_cli` 会失败：把新旧两版的 `installer.nsi` 对比一遍，把 Tauri 的改动合并进来，再改文件开头的版本。模板包含的其他文件随 CLI 走，版本不同可能编译失败，也可能悄悄出错。
- 三页：位置、安装、完成。每完成一步抽走一张纸（系统关掉动画时不抽）。更新程序运行的（`/P /UPDATE`）只有进度一页。标准窗口的按钮移到了窗口外面，仍然负责换页。
- 已经装过时第一页写“更新”或“重新安装”，位置不能改；直接覆盖，不像 Tauri 那样先卸载，和自动更新一致。装的是 MSI 时先卸载它。已装的版本更高时用红字提醒，但不拦。
- 桌面快捷方式在第一页选。已经装过而桌面上没有的，默认不勾。
- 进度只在每一步之间前进：NSIS 不提供单个文件解压到哪里。安装失败时留在这一页，标题换成“安装失败”，下面是原因。
- 全部在运行时按屏幕的缩放比例画。移到另一个缩放比例的屏幕上时大小不变。
- `makensis` 的警告 6000（没有声明的变量）等于错误，变量会变成普通文字；用 `npx tauri bundle … -v` 看。6010（`SkipIfPassive`）和 6040（`choowHowToInstall`）是 Tauri 自己的，可以忽略。
- **怎么看效果而不安装**：把 `target/release/nsis/x64/` 复制出来，去掉 `Section Install` 里的内容和写注册表的地方，用 `makensis` 编译，在隐藏桌面上运行，用 `PrintWindow` 截图（第 11 节）。真的安装只在断网的 Wine 容器里做；要先写一个 WebView2 的注册表键（`webview2.nsh` 读的那个），否则停在下载那一步。Wine 画的圆角有锯齿，Windows 上没有。
- 验证（2026-12-25）：Wine 里中英文的全新安装、覆盖安装、已有更高版本、换掉 MSI、静默安装、自动更新、文件夹不能写、WebView2 下载失败、卸载；真实 Windows 11 的隐藏桌面上，用不安装的版本看过每一页，缩放 100%、125%、150%、200%。

**登记为邮件程序**（`installer/`、`options.rs`、`mail_links.rs`，D-114）：只有正式版的安装包做，程序自己从不登记，也从不改默认程序，由用户在系统设置里选。
- Windows：两种安装包都写 `Colimail.mailto`、`Clients\Mail\Colimail\Capabilities` 和 `RegisteredApplications`，NSIS 写在 HKCU，MSI 写在 HKLM 并删掉前者留下的；卸载时删掉，更新时保留。Linux：deb 和 rpm 的 `.desktop` 文件带 `MimeType=x-scheme-handler/mailto`；AppImage 没有安装这一步，要用户自己登记。macOS 没做，那里要程序处理系统的事件，没有 Mac 可以试。
- 系统用 `--mail <链接>` 启动程序。**链接是任何网页都能写的**，没编码好的引号可能让它变成别的参数，所以 `--mail` 只取后面一个，再后面的一概不看（否则网页能让程序执行 `--uninstall` 或换数据目录）。不是 `mailto:` 开头或超过 64 KB 的不理。
- 程序已经在运行时，链接经 `instance.rs` 的回环连接交过去，也要那个随机串。然后和点邮件里的链接一样，只打开写信窗口，账户是第一个。锁着时先显示解锁界面，解锁后再打开；还没有账户时显示主窗口。
- 验证（2026-12-24）：NSIS 和 MSI 在断网的 Wine 里装、更新、互换、卸载，看注册表；deb 在容器里装和卸载，Thunderbird 仍是默认；开发版在 Windows 上用真实参数试过运行中和没运行时。真实的 Windows 设置页面和 Linux 桌面没有试。

**自动更新**（`updates.rs`，D-87、D-88）
- 只有正式版启用。数据打开 30 秒后第一次检查，之后每 24 小时一次，失败时 1 小时后再试，不打扰用户。设置里可以关掉或手动检查。只访问 GitHub，不带任何标识。
- 状态是引擎的 `UpdateState`，变化时发 `update` 事件，页面用 `query_update` 读。主窗口的提示条（15.13）、设置里的一块和打不开数据的界面共用 `components/updates.tsx`。
- 用户点了才下载。文件只在内存里，验证签名后才算下载好；退出后要重新下载。
- 安装：`quit::request_for_update` 走退出流程（第 8 节“退出”），没有事情要做时调用 `updates::install`：记下 `update.json`、关闭数据库、运行安装包、结束。Windows 上由安装包重新启动程序，其他系统由程序自己启动新版本。用户选择不退出时，更新仍是“已下载”。
- 下次启动时 `update.json` 里的版本和自己不同，就说明没有成功并提供重试；相同就打开窗口，即使启动参数是 `--background`。
- 有主密码而没解锁时不检查，因为设置在数据库里。只在托盘时发一条通知，同一版本只发一次。数据打不开时不自动检查，可以手动检查和安装。
- 错误只分四种：连不上、服务器上没有合适的、文件不可信、没有安装成功。

**发布流程**（`.github/workflows/release.yml`，D-89）
1. `Cargo.toml` 的版本改好、CHANGELOG 和 `apps/desktop/RELEASE_NOTES.md` 写好。后者既是 release 的正文，也会显示在 v1 的提示框里，所以要短，用纯文字。
2. 可以先在 GitHub 上手动运行一次，只构建，结果在运行记录的附件里。
3. 打标签 `v<版本>` 并推送。标签和版本不一致就失败。三个系统构建完后，`update-manifest.mjs` 写 `latest.json`，建草稿 release。
4. 下载草稿里的安装包检查，再由用户发布。**只有发布以后**，`releases/latest/download/latest.json` 才指向它，v1 和 v2 的用户才会收到更新。

**发布时照着做**（2.0.0；每一步都由用户决定，没有用户要求不要推送、打标签或发布）

2.0.1 有一处不同：更新的实测放在发布之后，用用户电脑上安装好的 2.0.0（D-128），所以下面前提 1 和步骤 1 里真实 Windows 的更新这次不做。

前提，缺一项都先不要打标签：
1. STATUS.md“需要用户处理”里标着“发布前”的几项都有了结论：代码签名证书、`OAUTH_CREDENTIALS_JSON` 是否和本机一致、真实 Windows 上的更新实测、怎样对待 v1 用户。
2. 已推送 `main`，CI 的三个系统和 Dovecot 任务都通过（2026-12-24 在 `e3169ae` 上全部通过，包括 macOS）。
3. 发布当天重跑 `cargo audit`（仓库根目录）、`npm audit` 和 `npm audit signatures`（`apps/desktop/`），看一遍 CodeQL 的发现，走一遍第 11 节的“桌面冒烟测试”。

步骤：
1. 在 GitHub 上从 `main` 手动运行一次 `release.yml`（只构建），下载附件：在真实的 Windows 上从 v1.0.2 更新和全新安装各走一遍，在 Mac 和 Linux 上至少能安装、打开、登录、收信、退出。
2. 把 CHANGELOG 里 2.0.0 的“Unreleased”改成当天的日期，核对它和 `RELEASE_NOTES.md`；删掉 README 里“还没有发布”的那段并改写版本说明。提交。
3. 把开发分支合并到 `main`（D-124），推送，标签打在它的最新提交上。
4. 打标签 `v2.0.0` 并推送，等 `release.yml` 建好草稿。检查附件齐全、`latest.json` 里九个平台都在。
5. 下载草稿里的安装包再试一次，然后由用户发布。**发布的那一刻起，v1 的用户就会不经同意地更新**，收不回来；出了问题只能再发一个更高的版本。
6. 用另一台装着 v1.0.2 的电脑确认能收到更新。
7. 按第 9 节把用户自己的数据切换到正式版。

用到的 secret：

| 名称 | 作用 | 现状（2026-12-23） |
|---|---|---|
| `OAUTH_CREDENTIALS_JSON` | 编进程序的 OAuth 客户端，没有就失败 | 有 |
| `TAURI_SIGNING_PRIVATE_KEY` | 更新签名，必须是 v1 用的那把，否则 v1 会拒绝 | 有 |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 上面那把的密码 | 没有；v1.0.2 就是这样签的，说明不需要 |
| `WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD` | 代码签名证书（PFX 的 Base64） | 没有，不签名 |
| `APPLE_CERTIFICATE`（P12 的 Base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | macOS 签名 | 没有，只有临时签名 |
| `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID` | macOS 公证 | 没有 |

现在的证书机构大多不再给能导出的 PFX，而是用硬件或云端签名。选了云端服务的话，要改“Import the certificate for Windows”那一步，写成 Tauri 的 `signCommand`。

每个系统的 `frontend-<系统>.tar.gz` 里是那次构建的页面和 source map，用来查日志里的行列号。

**v1.0.2 更新时的已知问题**（在标签的代码里，改不了；2026-12-23 实测）
- 它弹出“是否现在更新”，但不等回答就开始下载和安装，因为 Tauri 的对话框插件把 `confirm` 换成了异步的。所以 v2 一发布，v1 的用户下次打开就会更新。
- 在 macOS 和 Linux 上装好以后显示“Failed to install update”，因为它没有重新启动的权限。关掉再打开就是新版本。
- 在 Linux 上只能更新 AppImage，deb 会报格式错误，rpm 也不行。

**在本机测更新**：用 `tauri signer generate` 生成测试密钥，再叠加一份配置，把 `plugins.updater` 的 `pubkey` 和 `endpoints` 换成自己的，加上 `dangerousInsecureTransportProtocol`；另用 `{"version": "2.0.1"}` 做出新版本。不要在本机装安装包：Linux 的在容器里跑，Windows 的在断网的 Wine 容器里装。Wine 里没有 WebView2，程序跑不起来；它也不设置 `UPGRADINGPRODUCTCODE`，所以 MSI 更新时会误删开机启动项，Windows 不会。

## 13. 改代码时要注意

- 正式版的产品名、程序文件名、发布者和 UpgradeCode 不能改，否则更新后会装出两份；应用标识也不能改，数据目录以它命名。
- 日志里页面出错的位置是压缩后的行列号，对应的 source map 在 release 的 `frontend-<系统>.tar.gz` 里。
- 数据目录里新加的文件会被 `copy-to-release` 复制，只属于进程的要加进 `transfer.rs` 的 `LEFT_OUT`。
- 发布流程里用到的脚本不要写成 Bash：Windows 上检出时换行符会变，Bash 就跑不了（`.gitattributes` 能解决，但自动模式不让创建）。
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

## 14. 已知的限制和没有验证过的情况

阶段 1 到 4 留下的。阶段 5 的和要等长测、macOS、Linux 桌面的在 STATUS.md。

- **大邮箱**：50 万封只测了数据库部分，没测连着服务器的整体耗时，也没测机械硬盘和低配电脑；一次标记或移动几十万封、几千封的超长会话、超过 1.5 GB 的邮箱没测。
- **读信**：真实邮件的显示效果没有逐封看过；真实的系统代理和公司的 PAC 脚本下加载远程图片（用假的代理和脚本测过）、macOS 的 `quarantine` 标记没测。焦点在邮件正文里时快捷键和 F6 不起作用（D-13 的代价），只能用 Tab 或鼠标。
- **账户**：内置表里各家的服务器地址没有连过；浏览器重新登录只用模拟服务器测过；没有用关掉 IMAP 的真实 Outlook 账户走过提醒；邮件地址和登录名不同的 Microsoft 账户没测；系统钥匙串在 macOS 上没测。
- **邮件操作**：服务器接受 STORE 却不保存某个标记时，本地会一直显示已改；没有 COPYUID 而且副本过一会儿才出现时，邮件会短暂消失。Gmail 里加星标后，最多 10 分钟才出现在“已加星标”里。选中的邮件被别的程序删掉后仍留在选择里。真实收件箱里的归档没测。
- **文件夹**：两个文件夹互换名字时认不出来；没认出改名时，从旧文件夹移出或删除它的改动会消失，没有提示；新建文件夹的回答丢失、又马上被别人改名时，会多出一个空文件夹。Outlook 和 GMX 上连着时改名、几十万封的文件夹、别的分隔符没测。
- **P4-1**：从真正的 Word 里复制（用的是照 Word 格式写的 HTML）。
- **P4-2**：Thunderbird 等真实程序写的草稿（用的是自己拼的邮件）；真实账户断网时写草稿、换账户、没有草稿文件夹；没有 MOVE 的服务器上，替换别的程序写的草稿时 COPY 的回答恰好丢失，“已删除”里会多一份原件。关机时系统直接结束程序，最多丢最后一秒，没有实际关机试过。
- **P4-3**：引用在 Gmail 网页版、Outlook、Apple Mail 等程序里的实际样子（只在自己的阅读区看过生成的邮件）；真实新闻邮件的引用；几 MB 的 HTML 原文；PGP 和 S/MIME 邮件的转发（签名会成为附件）。没有写尺寸的跟踪像素认不出来，会留在引用里。整页都用绝对定位排版的原文，引用里可能被裁掉。
- **P4-4**：发出的邮件在 Gmail 网页版、Outlook、Apple Mail 里的样子（只在自己的阅读区看过）；别的服务商会不会自己保存副本、要多久（超过 10 秒会出现两份）；真实服务器的限额和 greylisting、真实的发信登录被拒（用假服务器测过）；几十 MB 的邮件在慢网络上发送；关机时正在发送；macOS 上的 Cmd+Q。
- **P4-5**：用鼠标从资源管理器真正拖文件、从剪贴板真正粘贴文件（拖放用 DevTools 传真实的文件，粘贴用页面事件模拟）；在写信窗口里点开附件（只试过另存）；macOS 和 Linux 上的拖放、粘贴和选文件窗口；接近上限的邮件和真实服务器的 552、程序附件被拒；慢网络上关窗后传大草稿，期间这个账户的同步要等它（25 MB 在 1 Mbit/s 上约 5 分钟，D-62）。没用过的“其他”服务商，第一次发送时才知道大小上限。

## 15. 界面设计规范（A2 叠羽）

用户 2026-12-23 选定（D-92），由 [PLAN.md](PLAN.md) 的 P5-8 到 P5-22 实现。本节写的是现在的样子和理由，改界面时一起改。

### 15.1 怎么用这一节

- 改界面前读：15.2 的全部规则、15.3 到 15.7，再读要改的那一小节。第 8 节“界面结构”说功能和数据怎样流动，本节说外观、动画、焦点和键盘；两处都提到的，要一起改。
- **数值以本节为准。** 效果图用来看样子和动画：`.dev-data/ui-design/a2.html`（浏览器打开，顶上可以切主题、语言、窗口大小、慢放），源码是同目录 `mockups/a2.html`、`mock.css`、`motion.js`。它们被 git 忽略，只在这台电脑上；没有的话，本节单独也足够实现。
- **效果图只是样子，不要照抄它的结构。** 它一次画出全部行，把整张卡片移来移去，真实程序不能这样做。两者有意不同的地方列在 15.17，按 15.17 做。
- 本节没写到的细节，按效果图；效果图也没有的，选最接近现有组件的做法，并补进本节。会改变用户看到的行为、要改引擎或要加功能的，先问用户。

### 15.2 规则

后面的小节用编号引用它们。违反任何一条都算没完成。U-1 的前半和 U-2 是改版期间的限制，以后要破例时先记进 DECISIONS.md。

| 编号 | 规则 |
|---|---|
| U-1 | 不改 `crates/`。不改 `capabilities/`、CSP、iframe 的 `sandbox`。`updates_tests.rs` 的 `pages_have_no_more_rights_than_they_need` 不改就能通过 |
| U-2 | 不加 npm 依赖。动画用自己的 `motion.ts`，图标用已有的 `lucide-react`，字体只用系统的 |
| U-3 | **一个元素的 `transform` 只能有一个主人。** 位置由 React 算的（列表行、固定定位的菜单），动画写在它里面的一层元素上；交给 `motion.ts` 的元素，React 的 `style` 里不能有 `transform`、`opacity`、`height`，也不能给它加会改 `transform` 的 Tailwind 类 |
| U-4 | **邮件的 iframe 不能换父元素，也不能因为动画重新挂载**，否则会重新加载（实测）。只对它的祖先做变换不会 |
| U-5 | 动画只是画面。DOM、焦点、`aria-*` 和数据在动作发生时就到最终状态，不等动画；去掉全部动画，功能必须完全一样。`onRest` 只能用来删除纯装饰的元素、关闭已经离场的弹窗、补一次尺寸。唯一的例外是弹窗：关闭后焦点要等退场结束才还给原来的元素（15.14） |
| U-6 | 每帧只改 `transform` 和 `opacity`。允许改 `height` 的只有两处：账户的折叠（15.9）和抄送密送行（15.15） |
| U-7 | 颜色只用 15.3 的变量，组件里不写颜色值，也不用 Tailwind 自带的色板。由 `src/style-rules.test.ts` 守住，U-8 也是 |
| U-8 | 不用字重 500（`font-medium`）：微软雅黑没有这一档，中文会显示成常规。只用 400 和 600 |
| U-9 | 每个能操作的元素都有看得见的键盘焦点，不能只靠光标或底色的细微变化。做法见 15.4“焦点” |
| U-10 | 只有图标的按钮都有 `aria-label` 和 `title`，有快捷键的写在 `title` 里，并有 `aria-keyshortcuts` |
| U-11 | 新文案同时加进 `en.ts` 和 `zh.ts`，组件里不写死文字 |
| U-12 | 会滚动的容器都有 `relative`（第 8 节），否则 `sr-only` 会把页面撑高 |
| U-13 | 不去掉现有的功能、快捷键和提示。换了位置的，在测试里换一种找法，**断言的行为不能删**。例外：用户 2026-12-24 要求精简文字，去掉了 35 条说明（D-100） |
| U-14 | 弹窗里窗口按钮排在内容之后，不能抢走“取消”的初始焦点（15.7） |
| U-15 | 平台只在 `src/platform.ts` 的 `platform()`（返回 `windows`、`macos`、`linux`）里判断，组件每次渲染时调用它，测试里可以替换。快捷键的写法在 `shortcuts.ts` 的 `commandKey`、`searchKey` 等函数里，是不是按着命令键用 `hasCommandKey` |
| U-16 | 界面文字按下面的“文字”写，由 `src/i18n/i18n.test.ts` 守住 |

**文字**（D-100，用户 2026-12-24 定；中英文都一样）：

- 一条只有一个短语或一句话，结尾和中间都没有句号。省略号、问号、冒号照常用。
- 默认不写说明。标题、按钮、图标已经说了的，安抚的话，操作方法，内部原理，“之后会……”，都不写。拿不准时先问：普通用户需要知道吗，看得懂吗？
- 用书面、紧凑的词：“无响应”“未添加附件”“需重新登录”，不用“没有”“还没”“这个”“请”（要用户重启或不要关窗时除外）。同一个意思只有一种说法：永久删除、移除（附件、原文、链接、收件人）、重命名、重试、重发、本机、账户。
- 原因（`error.*`）是标准的短语，“对象 + 状态”，不带标点和建议：“无法连接服务器”“认证失败”“文件夹已存在”。引用原因的写成“……失败：{reason}”，`{reason}` 后面不再有字。
- 按钮和它的提示、标题和正文不重复。对话框的标题说完了，就没有正文。
- **五类提醒必须有**，每类一个短语：永久删除后无法恢复；最近的改动将丢失；主密码忘记后无法找回；重发时收件人可能收到两封；不确定是否已发出。
- 去掉说明不等于去掉状态：图标按钮的 `aria-label` 和 `title`、`role="status"` 和 `role="alert"` 照旧（U-10）。

### 15.3 颜色

写在 `styles.css` 的 `:root` 和 `.dark`，用十六进制。每个变量都要加进 `@theme inline`（`--color-ground: var(--ground)`，依此类推），组件才能用它的类。

| 变量 | 浅色 | 深色 | 用途 |
|---|---|---|---|
| `--ground` | `#0f3b45` | `#0a2c34` | 窗口的底，也叫“底板” |
| `--ground-deep` | `#072229` | `#04161b` | 设置面板打开时，窗口后退露出的底 |
| `--ground-foreground` | `#e6f2f2` | `#dcebec` | 底板上的文字 |
| `--ground-muted` | `#a5c6ca` | `#94b5ba` | 底板上的次要文字和图标 |
| `--ground-accent` | `#17474f` | `#123b45` | 底板上鼠标经过 |
| `--ground-selected` | `#1b5461` | `#14464f` | 底板上选中，也是底板上按钮的底色 |
| `--ground-destructive` | `#ffb4ab` | `#ffb4ab` | 底板上的错误文字 |
| `--ground-star` | `#ffc64d` | `#ffc64d` | 底板上的星标 |
| `--ground-primary` / `-foreground` | `#dff3f1` / `#0b3a44` | 同左 | 底板上的主按钮：写信、发送 |
| `--background` | `#ffffff` | `#13232a` | 正文卡片、信纸 |
| `--list` | `#f3f8f8` | `#13232a` | 列表卡片 |
| `--sheet` | `#f3f8f8` | `#0f1d23` | 设置面板的底 |
| `--group` | `#ffffff` | `#1a2d35` | 设置面板里的分组 |
| `--foreground`、`--accent-foreground` | `#11272c` | `#e3ecec` | 卡片上的文字 |
| `--muted-foreground` | `#4d646a` | `#a5b9bd` | 卡片上的次要文字和图标 |
| `--accent`、`--muted` | `#e6f0f0` | `#1c333b` | 卡片上鼠标经过；附件、提示的底 |
| `--selected` | `#cfe8e8` | `#1f4c57` | 选中的行、地址块 |
| `--border` | `#dbe6e6` | `#2a4047` | 分隔线，只作装饰 |
| `--input` | `#6f888d` | `#6d878c` | 输入框、开关、描边按钮的边框 |
| `--primary` / `--primary-foreground` | `#0b6e80` / `#ffffff` | `#57bfca` / `#04252b` | 卡片上的主按钮、选中的分段 |
| `--link` | `#0b6577` | `#74cdd7` | 文字链接 |
| `--star` | `#a86400` | `#f0b429` | 星标 |
| `--destructive` | `#b3261e` | `#ff9d94` | 错误文字、危险按钮、最上面的横幅 |
| `--destructive-foreground` | `#ffffff` | `#04252b` | 横幅上的文字 |
| `--mail` | `#ffffff` | `#ffffff` | 邮件 iframe 的底，总是白色（D-13） |
| `--ring` | `#0b6e80` | `#74cdd7` | 焦点框 |
| `--unread-from` / `--unread-to` | `#1f7fd1` / `#25834d` | `#58adf0` / `#63cf8c` | 未读的羽毛，从上到下渐变 |
| `--tag-1` … `--tag-6` | `#0b6577` `#8a4b00` `#7a3b8f` `#3f6212` `#1e4fa3` `#9d2553` | `#74cdd7` `#eeb068` `#d3a4e4` `#a9d175` `#9dbdf7` `#f7a3bf` | 账户标签 |

没有 `--sidebar`：侧栏就是底板。另外三个变量不是单一颜色，两块里都有：`--lift`、`--float`（15.4 的两种阴影，类 `shadow-lift`、`shadow-float`）和 `--shade`（弹窗的遮罩，15.14，类 `bg-shade`）。`--close`、`--close-foreground`（窗口的关闭按钮，15.7）两块里的值相同。页面的底（`body`）是 `--ground`，和窗口的 `background_color` 一致，内容出来之前不闪白。

**底板和卡片的作用域。** 两种表面各自重新定义同一组变量，所以同一个 `Button`、`ImapHint` 放在哪里都对，不用另写变体。结构必须是这样，数值只写一遍，测试也读这几块：

```css
:root, .on-card { /* 上表“浅色”一列，全部变量 */ }
.dark, .dark .on-card { /* “深色”一列 */ }
.on-ground, .dark .on-ground {
  --foreground: var(--ground-foreground);        --accent-foreground: var(--ground-foreground);
  --muted-foreground: var(--ground-muted);       --background: var(--ground);
  --accent: var(--ground-accent);                --muted: var(--ground-accent);
  --selected: var(--ground-selected);            --border: var(--ground-selected);
  --input: var(--ground-muted);                  --link: var(--ground-foreground);
  --primary: var(--ground-primary);              --primary-foreground: var(--ground-primary-foreground);
  --destructive: var(--ground-destructive);      --star: var(--ground-star);
  --ring: var(--ground-foreground);
}
.on-ground, .on-card { color: var(--foreground); }   /* 在 @layer base 里，否则会盖过 text-* 的类 */
```

`--ground*`、`--unread-*`、`--tag-*` 不被作用域改动。变量按最近的祖先生效，所以卡片放在底板里会换回来；两个类不能放在同一个元素上。**卡片、弹窗的面板、菜单和提示条的根元素必须带 `on-card`**：它们在 DOM 里都可能是底板的后代，漏了就会继承底板的颜色。

**对比度。** 文字和底色至少 4.5，图标、边框、焦点框、星标、羽毛至少 3。上表的组合 2026-12-23 全部算过，最低 4.57。由 `src/tokens.test.ts` 守住：读 `styles.css`，算下面的组合。以后改颜色，先改这个测试认识的组合。
- 文字 ≥ 4.5：`ground-foreground`、`ground-muted`、`ground-destructive` 对 `ground`、`ground-accent`、`ground-selected`；`ground-primary-foreground` 对 `ground-primary`；`primary-foreground` 对 `primary`；`destructive-foreground` 对 `destructive`；`close-foreground` 对 `close`；`foreground`、`accent-foreground`、`muted-foreground`、`link`、`destructive` 对 `background`、`list`、`group`、`accent`、`muted`、`selected`；`tag-1` 到 `tag-6` 对 `list`、`group`、`accent`、`selected`；`foreground` 和九个 `ink-*` 对 `background` 和五个 `marker-*`。
- 图形 ≥ 3：`input` 对 `background`、`list`、`group`；`star`、`unread-from`、`unread-to` 对 `list`、`accent`、`selected`；`star` 对 `background`；`ground-star`、`ground-muted`（作边框）、`ground-foreground`（作焦点框）对 `ground`、`ground-accent`；`ring` 对 `background`、`list`、`group`、`selected`。

**账户标签**（`src/account-tags.ts`，纯函数，有单元测试）：`accountTags(accounts)` 返回每个账户的短名字和颜色序号。短名字先取域名的第一段（`northquay.example` → `northquay`）；有重复时，重复的那几个改用 `@` 前面的部分；还重复就用完整地址。比较时不分大小写；变长后的名字和别人的短名字相同时，只有它再变长。颜色按账户 ID 从小到大排队，对 6 取余，序号是 1 到 6。标签总是带文字，不能只靠颜色区分。

### 15.4 字体、尺寸和图标

- 字体：`"Segoe UI Variable Text", "Segoe UI", system-ui, "PingFang SC", "Microsoft YaHei UI", "Noto Sans CJK SC", sans-serif`。
- 字号（行高）：基本 14（1.45）；次要 12；地址和日期 13；阅读的正文 15（1.7）；写信的正文按设置，默认 Arial 14（1.6），和发出去的一样；段落最宽 74ch；信的主题 19（1.35）；面板标题 18；分组标题 13。数字用 `tabular-nums`。
- 圆角：窗口卡片（列表、正文、信纸）20；设置面板 26（只有上面两个角）；后退的窗口 24；其他弹窗 22；列表行 16；分组 18；提示条 16；菜单 14、菜单项 10；所有按钮、输入框、地址块、标签是药丸形（`rounded-full`）。邮件的 iframe 在深色主题下 14。没有直角的面板。
- 圆角的类：`rounded-card`、`rounded-window`、`rounded-sheet`、`rounded-dialog`、`rounded-group`、`rounded-notice`、`rounded-menu`、`rounded-item`（20、24、26、22、18、16、14、10），写在 `styles.css` 的 `@theme`。
- 按钮高：默认 34，小 30，图标按钮 34（`icon`），窄的时候和一行里挤着几个时 30（`icon-sm`）；底板上的主按钮 40（写信）或 36（回复、发送）。
- 阴影：只有叠在别的卡片上面的卡片才有，向上投：浅色 `0 -1px 0 rgb(17 39 44 / .08), 0 -8px 24px rgb(7 34 41 / .14)`，深色 `0 -1px 0 rgb(255 255 255 / .09), 0 -8px 24px rgb(0 0 0 / .4)`，变量 `--lift`。菜单和弹窗用 `0 12px 40px rgb(3 16 20 / .35)`。其他地方不用阴影。
- 焦点：`styles.css` 对所有元素的 `:focus-visible` 画 2 像素 `--ring`，离元素 2 像素（主按钮和 `--ring` 同色，贴着就看不见）。组件里不要写 `outline-none`；在会裁剪的容器边上，或后面的兄弟会盖住它时，用 `-outline-offset-2` 画在里面。例外：列表画在当前行上（15.10），写信的字段和编辑器用一条线（15.15），视觉隐藏的 `radio` 由它的 `label` 画。
- 层级：列表和正文 0，窄窗口的侧栏抽屉 20，窗口按钮 30，菜单 50，飞走的信 40，在抽屉上面、菜单下面，撤销的提示 45。弹窗由浏览器放在最上层。
- 图标：`strokeWidth` 1.75，16 像素，列表行里 14。颜色默认 `--muted-foreground`，不比旁边的文字重。
- 滚动条：`scrollbar-width: thin`，`scrollbar-color` 用 `--input` 的 60% 透明度和透明轨道。
- 蜂鸟标志：`src/assets/bird.png`，从仓库根目录的 `Colimail-icon.png` 裁出蜂鸟和信封，去掉白底，宽 158 像素。文件必须大于 4 KB，否则 Vite 把它变成 `data:` 地址，CSP 不允许；同时在 `vite.config.ts` 设 `build.assetsInlineLimit: 0`。

### 15.5 基础组件（`src/components/ui/`）

| 组件 | 做法 |
|---|---|
| `button.tsx` | 沿用 `cva`。变体：`default`（`--primary`）、`ground`（`--ground-primary`，只在底板上）、`soft`（底 `--selected`，在底板上就是 `--ground-selected`）、`outline`（1 像素 `--input` 边框，底透明）、`ghost`、`destructive`（`--destructive` 的边框和文字）。都是药丸形、字重 600（`ghost` 和 `outline` 是 400）。按下时 `scale: .95`，60 毫秒；松开 280 毫秒回弹，`cubic-bezier(.2,.9,.3,1)`。`scale` 是单独的 CSS 属性，不占用 `transform`。`ghost` 和 `outline` 里的图标是 `--muted-foreground`，自己带 `text-*` 类的除外 |
| `input.tsx` | `TextInput`：高 38，药丸形，`--input` 边框，焦点时 2 像素 `--ring`。`Select` 用原生 `<select>`，同样的外观，小号高 30；箭头是叠在上面的图标，所以外面有一层 `<span>`，`className` 给它。名字不叫 `Field`，因为 `account-form.tsx` 已经有一个。用在 `account-form`、`account-settings`、`folder-dialogs`、`move-dialog`、`search-box`、`edit-link`、写信的发件人。**不换**的：写信的主题和地址栏（整行就是输入框，15.15）、`toolbar.tsx` 里隐藏的选文件框、`lock.tsx` 的确认勾选框 |
| `switch.tsx` | 是 `<input type="checkbox" role="switch">`，36 × 20，关时 `--input`，开时 `--primary`。用在 `setting-rows.tsx` 的 `Check`。圆点直接换位置，没有动画 |
| `segmented.tsx` | 2 到 4 个互斥的选项。用 `<fieldset>` 和视觉隐藏的 `radio`，方向键可以切换，属性 `labelledBy` 是旁边文字的 ID；选中的底是一块会滑动的药丸（弹簧 `slide`）：`motion` 移动的是没有宽度的中点，药丸挂在它下面，宽度直接变，这样中途改主意时速度不断。只有选择变了才滑；第一次显示、文字换了语言时直接到位（弹窗打开之前量不到尺寸，靠 `ResizeObserver`）。用在设置的主题和语言 |
| `popover.tsx`（在 `components/`） | `menu.tsx` 和写信工具栏弹出的面板共用：位置、动画、焦点、按 Esc 或点别处关闭。`opener` 是打开它的按钮，再点一次就关 |
| `menu.tsx` | 用 `createPortal` 放到 `document.body`，因为折叠区和卡片会裁掉它，带 `transform` 的祖先会改变 `position: fixed` 的参照。出现时从打开它的位置放大（弹簧 `pop`，`s` 从 .92，`o` 从 0），变换写在里面一层（U-3）。React 的事件会穿过 portal，所以要有 `stopPropagation` 的地方不能去掉。模态弹窗里不能用它：`body` 上的东西那时点不到 |
| `star-icon.tsx`（在 `components/`） | 列表和阅读区的星标。状态变了就从 `s` .6 弹回 1（`pop`），不管是点击、快捷键还是同步引起的；第一次显示时不动 |
| `dialog.tsx` | 见 15.14 |

### 15.6 动画（`src/motion.ts`）

照苹果的做法：运动是弹簧，不是定时的曲线；从现在的位置和速度出发，所以随时可以改主意；东西从哪里来，就回哪里去；手在拖的时候完全跟手，松开后带着松手时的速度继续。

**接口**

```ts
export type Pose = { x?: number; y?: number; s?: number; o?: number; h?: number }; // 像素、比例、不透明度、高度
export type Spring = {
  r?: number;            // response，秒，大约多久到位
  d?: number;            // damping，1 不回弹，越小越弹
  wait?: number;         // 秒
  v?: Pose;              // 松手时的速度，每秒
  onRest?: () => void;   // 只能做 U-5 允许的事
};
export const motion: {
  set(el: HTMLElement, pose: Pose): void;                  // 立即到位，速度清零
  to(el: HTMLElement, pose: Pose, spring?: Spring): void;  // 从现在的位置和速度走过去
  now(el: HTMLElement, key: keyof Pose): number;           // 没动过时 x、y 是 0，s、o 是 1
  shift(el: HTMLElement, by: { x?; y? }): void;            // 页面刚把它放到了别处：连同目标一起平移，速度不变，看上去还在原处
  adopt(el: HTMLElement, from: HTMLElement): void;         // el 刚代替了 from：接过它的位置、速度和目标
};
export function isStill(): boolean;                        // 现在不该有动画
```

**行为**，每条都要有单元测试（`motion.test.ts`，用假的 `requestAnimationFrame` 和时钟）：
1. 每个元素、每个属性各有位置和速度。`to` 只覆盖给出的属性，别的继续走。同一元素再次 `to`，沿用当时的位置和速度，换成新的参数和 `onRest`，旧的 `onRest` 不再调用。
   `onRest` 等整个元素都到位才调用；`set` 让元素整个停下时，还没调用的 `onRest` 作废。`wait` 期间，原来在动的照旧往原来的目标走，不停在半路。`v` 只对这次给出的属性有效。
2. 全部元素共用一个 `requestAnimationFrame` 循环，没有东西在动时停掉。每帧经过的时间最多按 34 毫秒算。
3. 每帧拆成不超过 4 毫秒的小步，半隐式欧拉：`w = 2π / r`；`v += (-w² (p - 目标) - 2 d w v) h`；`p += v h`。
4. 停下的条件：离目标和速度都很小（x、y、h：0.3 像素，s：0.0005，o：0.004；速度是它的 12 倍）。停下时正好等于目标。
5. 写成 `transform: translate3d(x, y, 0) scale(s)`、`opacity`、`height`。到位后如果是原位（x、y 为 0，s、o 为 1），清掉 `transform`、`opacity` 和 `will-change`，免得留下层和新的定位参照；`height` 由调用方决定是否清掉，清掉以后再动它时重新量 `offsetHeight`。
6. 元素离开了文档就从循环里拿掉，不调用 `onRest`。
7. 先从列表里拿掉、清掉 `onRest`，再调用它，这样它里面可以再开始同一个元素的动画。它抛出异常时用 `reportError` 报出去，不影响别的元素。
8. **`isStill()` 为真时，`to` 等于 `set` 加上马上调用 `onRest`。** 三种情况为真：系统要求减少动态效果；没有 `matchMedia`；`document.hidden`（这时没有帧，动画会永远停在半路）。页面在动画中途变成隐藏时（`visibilitychange`），正在动的全部立即到位并调用 `onRest`。减少动态效果时，`o` 从 0 变 1 的仍做 120 毫秒的淡入（`element.animate`，CSP 允许，已实测）。

测试环境：`src/test-setup.ts`（`vite.config.ts` 的 `test.setupFiles`）让 `matchMedia` 对 `prefers-reduced-motion` 返回真。组件测试因此不用等动画，也正好检查 U-5。测 `motion.ts` 自己时再换掉。

**弹簧的种类**（导出为常量 `springs`，组件里不写数字）

| 名字 | r | d | 用在 |
|---|---|---|---|
| `slide` | 0.30 | 1 | 选中的底色滑动、分段按钮 |
| `enter` | 0.36 | 1 | 新的信进来 |
| `settle` | 0.38 | 1 | 列表合拢、其他默认 |
| `front` | 0.42 | 0.86 | 会话里最前面的卡片 |
| `fan` | 0.42 | 0.92 | 会话里其他卡片、文件夹折叠 |
| `sheet` | 0.46 | 0.92 | 面板升起，窗口后退 |
| `leave` | 0.40 | 1 | 面板落下，行划走 |
| `back` | 0.40 | 0.86 | 面板没有拖够，弹回去 |
| `fly` | 0.52 | 1 | 归档的信飞走 |
| `vanish` | 0.22 | 1 | 飞走的信变淡 |
| `pop` | 0.28 | 0.85 | 菜单、弹窗出现，按钮和星标回弹 |
| `dismiss` | 0.20 | 1 | 弹窗退场 |
| `shake` | 0.25 | 0.35 | 密码错误时卡片晃一次 |

**什么时候不做动画**（直接 `set`）：第一次渲染；窗口改变大小时；滚动时和停下后 150 毫秒内；切换文件夹或搜索时的列表；两次换信间隔不到 150 毫秒（按住 J）；位移超过可见高度；一次要动 40 个以上元素。出错界面完全不用 `motion.ts`。

### 15.7 窗口和标题栏

| 系统 | 做法 |
|---|---|
| Windows | `decorations(false)`。阴影、圆角、八个方向的缩放边、最大化不盖住任务栏，都由系统和 Tauri 提供（实测）。拖动区用 CSS `app-region: drag`，系统把它当标题栏：能拖动、双击最大化、右键出系统菜单。窗口按钮自己画 |
| macOS | `title_bar_style(TitleBarStyle::Overlay)`、`hidden_title(true)`、`traffic_light_position` 让红黄绿按钮在 56 像素高的顶条里垂直居中、距左 16。拖动区在 `mousedown` 时调用自己的命令，由 Rust 执行 `start_dragging`；双击切换最大化。不能在真机上看，写进 STATUS.md 的“未验证” |
| Linux | 保留系统标题栏，不画按钮，没有拖动区（D-93） |

**Rust**（`apps/desktop/src-tauri/src/chrome.rs`）
- `chrome::blend(builder)` 按上表设置窗口，`message_view.rs` 和 `compose_window.rs` 的两个 `open_window` 都用它。再给两种窗口设 `background_color`（`#0f3b45`），免得页面画出来之前闪白。最小的大小：主窗口 760 × 520，写信窗口 480 × 480（15.15）。
- 命令 `action_window(window, act)`：`act` 是 `minimize`、`toggle_maximize`、`close`、`drag`。`close` 用 `window.close()`，它会发出 `CloseRequested`，所以写信窗口先保存、主窗口关掉后留在托盘，都不变（实测）。命令 `query_window(window)` 返回是否最大化。两个命令都不要 `Api`：锁定、数据打不开时也要能用。它们是程序自己的命令，不需要权限（U-1）。

**页面**（`src/components/window-chrome.tsx`）
- `<WindowControls />`：`platform()` 是 `windows` 时才有内容。名字是“最小化窗口”“最大化窗口”“还原窗口”“关闭窗口”（英文 Minimize window、Maximize window、Restore window、Close window），不能只叫“关闭”，会和弹窗里的重名。三个 46 × 32 的按钮，贴着窗口右上角，`position: fixed`；鼠标经过时 `--accent`，关闭按钮是 `#c42b1c` 配白色（这两个值是系统惯例，U-7 的唯一例外，放在变量 `--close`、`--close-foreground` 里）。`tabIndex={-1}`，和系统的标题栏一样不参加 Tab。窗口 `resize` 时调用 `query_window`，最大化后图标换成“还原”。
- `<DragArea>`：顶条的容器。Windows 上加 CSS 类 `drag`；macOS 上处理 `mousedown` 和双击。里面的按钮、输入框、链接自动不算拖动区（CSS：`.drag :is(button, input, select, a, [role="button"]) { app-region: no-drag }`；macOS 用 `closest` 判断）。
- **放在哪里**：`<WindowControls />` 只放在两处：`App.tsx` 的 `Frame`（主窗口、写信、解锁、数据打不开都经过它，`Gate` 还在等的时候也有），和 `ErrorBoundary` 的出错界面。都在会做变换或会变成 `inert` 的元素之外（设置面板会让 `Shell` 的根做变换，发送时写信页的根是 `inert`），在 DOM 里排在内容之后。`<DragArea>` 则放在每个页面自己的顶上。出错界面不能依赖别的组件的状态。
- **弹窗打开时**，`showModal` 会让弹窗以外的按钮都点不到（实测），所以 `Dialog` 里再放一个 `<WindowControls />`，排在内容之后（U-14）。
- **弹窗打开时窗口仍然能拖**，和原来有系统标题栏时一致：只有面板、菜单和窗口按钮不是拖动区，露出来的顶条仍是。遮罩会挡住下面的 `DragArea`（macOS 靠 `mousedown`），所以弹窗里有自己的一条，盖在遮罩上面。因此点顶条那一段遮罩不会关掉快捷键帮助。
- 主窗口没有单独的一条：侧栏（窄窗口里是窄条）顶上 56、列表卡片上方 10、正文卡片上方 56 各是一块 `<DragArea>`，分隔条的空隙不是。弹窗里的拖动区高 56。
- `<TopBar />` 是解锁、打不开、出错和还没有账户时顶上现成的一条，56 高，Linux 上没有。写信窗口的顶条有按钮，直接用 `DragArea`（15.15）。`App.tsx` 的横幅在它上面，所以横幅自己也是拖动区，并给窗口按钮让出位置。
- **拖动区会穿过盖在上面的东西**：弹窗打开时，下面的拖动区仍然有效（实测），而设置面板、弹窗、菜单、抽屉都可能盖到顶条。所以弹窗的面板、`[role="menu"]`、抽屉和 `<WindowControls />` 都要有 `app-region: no-drag`（类 `no-drag`），它们在 DOM 里都排在拖动区之后。macOS 上靠 `closest` 判断，没有这个问题。
- **`no-drag` 不能写在会滚动或会动的内容的祖先上**，要写在它后面一块同样大小的空元素上（见 `dialog.tsx`）。WebView2 里子元素总是沿用祖先的值，写 `none` 也没用，而且按没有裁剪的位置算，滚出去的内容会让看不见的地方也拖不动；变换的动画也不会让它重新计算（2026-12-23 实测）。
- 右上角 138 像素宽、32 像素高的地方留给按钮，任何内容都不能放在那里；macOS 上是左上角 78 像素宽、56 像素高。
- 邮件内容里写 `app-region` 不起作用：清洗时没有删掉它，但它在 iframe 里不影响窗口（2026-12-23 用构建版实测）。
- **拖文件到写信窗口的顶条上**：Windows 不把标题栏区域里的事交给页面，所以页面一发现有文件拖进来，顶条就暂时不是拖动区（`DragArea` 的 `takesFiles`），直到拖放结束。从窗口上方直接进到顶条时，页面还不知道，要先碰到下面的内容（15.17）。写信窗口还关掉了 `drag_and_drop`，否则窗口自己会收下文件却什么也不做。
- 已知的损失：
  - 鼠标停在最大化按钮上，不会出现 Windows 11 的分屏菜单；Win+Z 和拖到屏幕边缘仍然可用。
  - 页面卡死时，自己画的按钮和 **Alt+F4 都没有反应**：按键先交给页面，页面不回答，WebView2 就不往下传（2026-12-23 在隐藏桌面上让页面死循环，给 WebView2 的窗口发这个键，三次都没关掉；页面正常时能关）。能用的是任务栏图标上的“关闭窗口”，或在顶条上点右键出来的系统菜单，它们发的 `SC_CLOSE` 直接到窗口（实测）。写信窗口第一次会等页面保存，过 3 秒再关一次才关掉，和以前一样。以前标题栏上的关闭按钮在这时也能用，现在不能。同一个程序的窗口共用一个页面进程，所以一个卡死，全部都卡。

### 15.8 主窗口的布局

```
┌──────────────────────── 底板 on-ground ─────────────────────────┐
│ 侧栏 224     │╭ 列表卡片 332 ╮│ 正文区（剩下的宽度）   ─ □ ✕    │
│ 标志    56高 ││ 搜索          ││ 顶条 56：回复 … 删除   （拖动） │
│ 写信         ││ 行 76         ││ 主题 40                [5 封]   │
│ 文件夹       ││               ││ ╭───── 会话的卡片 ─────╮        │
│ 设置         │╰──────────────╯│ ╰──────────────────────╯        │
│              │ 提示条（15.13，占列表和正文的宽度，没有就不占地方）│
└─────────────────────────────────────────────────────────────────┘
```

- 列表卡片上下各留 10；正文区左、右、下各留 10。侧栏内边距左右 10、下 10。
- 两个分隔条（`splitter.tsx`）仍能用鼠标和方向键调。没有竖线：热区 10 像素宽，在两块之间的空隙里；鼠标经过或有焦点时，中间出现一条 3 像素宽、40 像素高的药丸，颜色 `--ground-muted`；键盘焦点框围着药丸，不围整条空隙。
- 尺寸：侧栏 180 到 360（含右边的空隙），默认 224；列表 240 到 640，默认 332，这样 1200 宽的窗口里正文卡片宽 624，去掉滚动条还放得下 600 宽的邮件；正文区至少 440（含两边的空隙）。放不下时各自停在最小值，正文区让步。默认值在 `settings.ts`，只保存和默认不同的设置，所以改了默认值，没有选过的人也会用上；以前全部都存，那样存下的 372 不算选过。已存的宽度超出范围时由 `clampWidth` 收回来。
- 正文区窄于 500 像素时（容器查询），顶条的按钮变成 30，回复只剩图标。
- **窄窗口**（页面宽度小于 1000）：侧栏变成 60 像素的窄条（`panes/Rail.tsx`；macOS 上 78，顶上空出 56 给红黄绿按钮，不放标志），从上到下是标志、写信、统一收件箱（只有一个账户时是收件箱）、“账户和文件夹”、最底下的设置，都只有图标，按钮 40 × 40；未读数用右上角的小圆点表示，读屏软件能读到数字。还没有账户时没有窄条（15.16）。打开着的不是收件箱时，“账户和文件夹”用 `--selected`。F6 到侧栏时，焦点落在窄条上选中的那一个。
  - 点“账户和文件夹”，完整的侧栏（`components/drawer.tsx`，宽 264，里面是同一个 `<Sidebar>`）从窗口左边滑出来，盖住窄条和列表，右边两个角圆角 20，后面是遮罩 `--shade`。滑出用 `sheet`，收回用 `leave`。选了文件夹、按 Esc、点别处就收回，焦点回到按钮；点了新邮件通知也收回，否则会盖住那封信。写信和设置不收回。
  - 抽屉打开时，它下面的一切都是 `inert`。一开始收回，抽屉自己就是 `inert`，下面的马上能用，到位后从页面里拿掉（U-5）；中途再打开，从当时的位置回去。
  - **拖动区**：抽屉里 `Sidebar` 的顶上不是拖动区（`isInDrawer`），抽屉下面垫一块 `no-drag`（15.7），只在打开时有。露出来的列表上方和正文上方仍能拖窗口，所以在 Windows 上点那里不会收回抽屉，和弹窗一样。macOS 上只有最上面 10 像素能拖。
  - 从抽屉里打开的菜单（在 `document.body` 里）不算“点别处”；菜单或弹窗开着时，Esc 和点击只关它们，焦点回到打开它们的按钮。
  - **快捷键**：抽屉打开时，对邮件起作用的（J、K、N、P、O、U、S、E、M、Del、R、A、F）什么也不做，因为邮件被盖住了，看不见改了什么。写信、设置、帮助、检查新邮件照常。Ctrl+F、F6、Shift+F6 先收回抽屉，再到搜索框、列表、阅读区。
  - **换宽度**：只换 `data-folder-pane` 里面的东西，列表、搜索框和阅读区不重新挂载，所以选中的邮件、滚动位置、搜索和邮件的 iframe 都不变。拉宽到 1000 以上时抽屉马上消失，再变窄也不会自己出来。原来有焦点的东西没有了，焦点就到新的侧栏、窄条或抽屉里选中的那一个（`useKeptFocus`），包括弹窗关闭后找不到原来的按钮时。
  - 不属于显示的逻辑在 `Sidebar` 外面：打开哪个文件夹在 `usePlace`（`place.ts`），文件夹弹窗（`FolderDialog`）的状态在 `Shell`。
  - 任一账户有问题时，“账户和文件夹”按钮显示 `TriangleAlert`，`aria-label` 和 `title` 写出是哪个账户、什么原因，每个账户一行。

### 15.9 侧栏（`panes/Sidebar.tsx`、`components/settings-bar.tsx`）

- 顶上 56 像素是 `DragArea`：标志加 “Colimail”（macOS 上留给红黄绿按钮）。“写信”按钮和底部的设置不随文件夹滚动。
- 每一项高 32，间隔 1，药丸形，左右内边距 12；子文件夹每级缩进 22，最多到宽度的一半，否则很深的文件夹没有地方写名字。选中 `--selected`，字重 600。文件夹按钮有 `data-account-id`、`data-folder-id`、`data-folder-role`，账户标题有 `data-account-id`（15.12 用）。
- **账户的标题**是一个按钮（`aria-expanded`），文字是完整的邮箱地址，截断时有 `title`；`displayName` 不再显示在这里，因为两个账户可以重名。左边的箭头展开时转 90 度。收起时右边显示收件箱的未读数。打开着的文件夹在收起的账户里时，标题用 `--selected`。收起的账户记在 `settings.ts` 的 `collapsedAccounts`（账户 ID 的数组，默认空，也就是都展开），账户没了就去掉。
- 标题右边，鼠标经过或有焦点时出现两个图标按钮：“检查新邮件”和“更多”（菜单：新文件夹、账户设置）。同样的菜单也能用右键打开。菜单项的 `aria-label` 带地址（`folder.createFor`、`accounts.manage`），“检查新邮件”用 `accounts.syncNow`。它们出现时占未读数的位置，读屏软件仍读得到未读数。
- **状态**：已是最新时什么都不显示。正在同步时，未读数旁边有一个转动的小图标。有问题时，标题下面一行小字写原因（`--destructive`，最多两行，`title` 是全文），下面是重新登录的按钮或打开 IMAP 的提示。状态对读屏软件总是有文字。
- **折叠的动画**（`components/fold.tsx`）：DOM 是嵌套的列表，每个文件夹的那一行（`data-fold-row`）是交给 `motion` 的元素，容器 `overflow: hidden`。收起：第 `i` 行（从上往下数，含子文件夹）的 `y` 到 `-(它的 offsetTop) - 33 + min(i, 3) × 3`，`s` 到 0.94，同时容器的 `h` 到 0，弹簧 `fan`，每行晚 8 毫秒，从最下面的一行开始；展开相反，从最上面开始。行的背景必须是不透明的 `--ground`，`z-index` 从上到下递减，这样是一张压一张，不会透字。展开到位后清掉容器的 `height`。收起的容器设 `inert`。文件夹超过 40 个时只动容器的 `h`。每个账户的 `section` 有 `contain: layout paint` 和 `will-change: transform`，这样一个账户折叠时，下面的账户只是移动，不用每帧重画；缺一个，下面有几十个文件夹时 4 倍降速下 95% 的帧就到 18.7 毫秒，两个都有是 12.6。
- 打开着的文件夹在收起的账户里时，`data-pane-focus` 也移到账户标题上，否则 F6 会把焦点交给 `inert` 里的元素。
- “添加账户”仍在文件夹列表的末尾；读不出账户、读不出文件夹时那里有提示。

### 15.10 列表（`panes/MessageList.tsx`、`MailboxMessages.tsx`、`SearchResults.tsx`、`components/search-box.tsx`）

- `ROW_HEIGHT` 是 76。`ListState` 的 `index` 是当前行的位置，阅读区用它判断方向；它和 `active` 总是一起变，中间不会有新的信配旧的位置。各页读到的总数可能新旧不同，以最晚读到的为准，只看先读到的那一页时也不退回去（`message-rows.ts`），否则总数和要读的页会互相改来改去，直到 React 报错。行高写在这个常量、`Row` 和 `Placeholder` 的类里，还有 `App.test.tsx` 和 `virtual.test.ts` 的几处，要一起改。
- **一行分两层**（U-3，`panes/ListRow.tsx`）：外层 `h-[76px]`，`transform` 由 React 设，不能有 `overflow-hidden`，否则内层的位移会被裁掉；内层（`data-row-body`）左右各缩进 8，高 74，圆角 16，交给 `motion`，用 `memo` 包住，滚动时不重新渲染。装行的那一层要 `overflow-clip` 和 `min-h-full`，否则正在移动的行会撑出滚动条。内边距上 9、左 22、右 12。
  - 第一行（高 20）：发件人（草稿标记在前；用户自己写的是“致 对方”，见第 8 节“谁”），会话的封数（12，`--muted-foreground`），右边是回复过的箭头、附件、星标、时间。
  - 第二行（高 20）：主题。第三行（高 18，字号 12）：摘要占满剩下的宽度，最右边是账户标签（只在统一收件箱和搜索所有账户时），`title` 和读屏软件的文字是完整地址。
  - 未读：发件人和主题字重 600，左边一片“羽毛”：左 8、上 13、宽 6、高 32，圆角 6 2 6 2，`--unread-from` 到 `--unread-to` 的渐变。羽毛是全程序唯一的渐变。
  - 回复过（`row.answered`）：图标 `Reply`，加 `sr-only` 文字（`list.answered`）。
  - 没有分隔线。鼠标经过 `--accent`，未选中时才有。
- **选中的底色**：只选一行时，是一块单独的元素（`data-pill`），也分两层：外层由 React 放在 `rowOffset` 算出的位置，内层做动画。换行时用 FLIP：内层先 `set` 到“旧位置减新位置”，再 `slide` 到 0。选中多行时没有这一块，每一行自己有底色，键盘接着走的那一行另有 1 像素 `--primary` 的框。位置在渲染时直接查，不等选择的状态更新，否则来新邮件时会错开一帧。行因为数据变化而移动时（下面的“行移动”），底色和选中的那一行用同样的位移、弹簧和延迟，两者不能错开。
- **焦点**：列表有键盘焦点时，焦点框画在当前行上（列表的 `:focus-visible` 决定），不再画在整个列表四周；没有当前行时画在卡片内侧。
- **行移动**（`panes/list-motion.ts`，行划走和底色也在这里）：数据更新后，更新前后都看得见的行（按 `rowKey`），把“旧位置减新位置”`set` 到内层，再 `settle` 到 0，从变化的地方往下每行晚 12 毫秒，最多晚 96 毫秒。只在滚动位置没变、选的还是同一个列表时做。前后的位置都由序号算出，不量页面；比较的是渲染着的行（含看不见的几行），否则从下面补进来的行会突然出现。新来的行晚 96 毫秒淡入，免得和还没让开的行叠在一起。任何滚动之后 150 毫秒内都不动，包括按键带来的：按 J 到了底边，底色留在原处，换的是下面的行。
- **行划走**：操作成功、而且行真的会离开这个列表时，被选中而且看得见的行，内层 `x` 到 -420、`o` 到 0（`leave`），留在 DOM 里，直到数据更新后自然消失。不改数据，也不提前从列表里去掉。
  - **成功不等于会离开。** 下面几种情况行还在，不能划走：在搜索结果里归档或移动（删除和垃圾邮件会从结果里隐藏，`Shell.tsx` 的 `hidden`）；在归档文件夹里再归档；在 Gmail 收件箱以外的文件夹里归档；在统一收件箱里移动到收件箱；在 Gmail 的“所有邮件”和“已加星标”里移动（它们不是标签，换掉的是别的标签）。由 `place.ts` 的 `leavesList` 判断，`Shell` 告诉 `leave(slide, keys)`。
  - `keys` 是被移走的行。命令完成之前用户已经换到别的行时，选择留在那里，划走的仍是被移走的行。
  - **下一行**是下面最近的一行，没有就往上找。正在离开、但列表的数据里还有的行（移走后 1 秒内，`MessageList` 的 `leaving`）不算，否则在列表末尾再按 E，会退回刚移走的那一行。一行也不剩时，什么都不选。
  - **命令还没完成时又按了一次**（连按 E）：这一次是给下一行的，等命令成功、换到下一行以后再做（`Shell` 的 `removing`），所以按几次就恰好处理几行。命令失败、要先回答问题（移动、彻底删除）、换了列表时，等着的都作废。按住不放产生的重复按键不排队，松手后不会接着处理。`ListHandle.chosen()` 总是返回最新的选择，包括还没画出来的。命令完成前列表可能已经重新读过，记下的位置就旧了，所以 `leave` 按行的编号重新找位置；那一行已经不在时，用还有它的上一份列表找下一行，否则会跳过一封。
  - 保险：1 秒内列表没有更新的，用 `settle` 回到原位；更新后仍在列表里的，再等 250 毫秒才回来，因为连着归档时，读到的可能是这一封离开之前的列表，马上回来会闪一下。列表里不能留下看不见的行。
  - 减少动态效果时不划走，行留在原处，直到列表更新。在搜索结果里删除，行马上隐藏（U-5），所以看不到划走，只看到下面的行合拢。
  - 命令失败时，因为还没有开始划，什么都不动。
- 搜索框在列表卡片顶部，高 38。搜索时下面是一行：左边“找到 N 封”，右边账户筛选（小的 `Select`，只有一个账户时没有）；再下面一行小字是搜索范围的说明。这两行在 `SearchResults`。没有结果时不显示“找到 0 封”（读屏软件仍会读到），中间（`panes/Empty.tsx`）显示“没有找到”、范围说明和“清除搜索”按钮，按了以后焦点回到搜索框；账户筛选留着，可以换一个账户。
- 空文件夹：列表中间一个 32 像素的图标和一句说明。

### 15.11 阅读区（`panes/ReadingPane.tsx`、`MessageCard.tsx`，`panes/ConversationDeck.tsx`）

**分工**：`ReadingPane` 不按邮件重建，顶条、主题行、空白信纸一直在，所以按了顶条的按钮换信以后，焦点还在那个按钮上。读哪一封、展开没有，由它里面的 `useConversation` 决定。`panes/deck.ts` 是算位置的纯函数，`panes/deck-motion.ts` 的 `useDeck` 是正文卡片、空白信纸和各条的位置与动画的唯一主人，换信的进场也在里面（U-3）；`ConversationDeck.tsx` 只画各条。只有 `MessageCard` 以邮件 ID 作 `key`。正文卡片里的焦点随旧的卡片消失时，交给新的卡片（`useKeptFocus`）。`main` 有 `overflow-y: clip`，否则移动中的卡片会让页面可以滚动。

**顶条**（高 56，`DragArea`，右边留出窗口按钮）：回复（`soft`，带文字）、全部回复、转发，隔 10，星标、已读、打印、归档、移动、垃圾邮件、删除：
- 星标、已读改的是正在读的那封；回复、转发针对正在读的那封。
- 阅读区（不含左边的空隙）变窄时依次让位：窄于 580 像素，按钮 30，第一个按钮只剩图标；窄于 484，没有垃圾邮件；窄于 452，没有打印。让位的在“更多”菜单里都有。窗口按钮左边总留至少 28 像素，也用来拖动窗口（宽 760 到 1300 之间中英文都量过）；加按钮时要重新算这三个数。
- **垃圾邮件**：`!`，图标 `ShieldAlert`；选中的行在垃圾邮件文件夹里时是“非垃圾邮件”，`ShieldCheck`。搜索结果里看当前那一行是不是只在垃圾邮件里（`MessageRow.isJunk`）。阅读区窄于 484 像素时顶条放不下，所以“更多”菜单里总有这一项。草稿没有。对象和下表的归档、移动、删除相同。
- **打印**（图标 `Printer`，`PrintButton`）：打印卡片里的那封，不管整个会话，所以放在三个整理按钮前面。正文没到时按钮在原位，变淡，用 `aria-disabled` 而不是 `disabled`，这样焦点不会丢。阅读区窄于 452 像素时让位，“更多”菜单里总有这一项。选中多行时没有打印，因为一次只打印一封。
- **归档、移动、删除**只有一排，和快捷键一致；只管一封的在“更多”菜单里，免得两排一样的图标点错（改版前就是那样）：

  | 情况 | 顶条的三个按钮，和 E、M、Del | “更多”菜单 |
  |---|---|---|
  | 会话行，多于一封 | 当前文件夹里的整个会话（`onRemoveChosen`）。`aria-label` 是“整个会话: 删除” | 只归档、移动、删除这一封（`onRemoveMessage`） |
  | 会话行，只有一封；或不按会话显示 | 这一封（`onRemoveChosen`），`aria-label` 是“删除” | 没有这三项 |
  | 搜索结果，会话有多封 | 正在读的这一封（`onRemoveMessage`），快捷键仍管列表里选中的那封 | 没有这三项 |
  | “已删除”文件夹 | 同上，文字是“永久删除” | 同上，“仅永久删除此邮件” |

  会话还没读到时，用列表行的 `threadSize` 判断是不是多于一封，否则按钮会先说“删除”，删的却是整个会话。在搜索结果里换到会话的另一封以后，按钮和快捷键对的不是同一封，这时按钮不写快捷键。
- 草稿：第一个按钮是“继续编辑”，没有回复和转发。没有选中邮件时，顶条只剩拖动区。

**主题行**：底板上，白字，19，最多两行，`title` 是全文，文字可以选中。右边是会话按钮（`soft`，图标 `MessagesSquare`，文字“5 封”，展开时“收起”，`aria-expanded`，快捷键 O）；只有一封时没有。有未读而且多于一封时，左边再有“全部标为已读”。

**正文卡片**（`on-card`，圆角 20）：
- 头上两行。第一行：发件人（600；多个时用逗号全部列出，截断时 `title` 是全部）、地址（13，次要色，可截断；只有一个发件人而且有名字时才显示）、完整日期、“更多”按钮。地址和日期能选中。阅读区窄于 500 像素时，日期另起一行。第二行（`panes/MessagePeople.tsx`）是一个高 24 的按钮，字号 12：“致”“抄送”“密送”各最多三个名字，后面写另外还有几人；放不下时各自截断。点开后，下面列出发件人、收件人、抄送、密送的名字和地址，13，最高 160，再多就滚动；每一类先列 50 人，按“显示全部”才全列。列出来的是普通文字，可以选中复制。换一封信就收起。纯文本很长时这两行留在卡片顶上，其余的一起滚动。
- “更多”菜单（`Menu`）：显示纯文本或显示原格式（有 HTML 时）；会话多于一封时，再有“仅归档此邮件”“仅移动此邮件”“仅将此邮件标为垃圾邮件”“仅删除此邮件”（`onRemoveMessage`），否则只有垃圾邮件一项。没有可用的项时不显示按钮。
- 附件：高 34 的药丸，底 `--accent`，名字、大小；能打开的，右边有另存按钮。
- 远程图片的提示（只在图片被拦截时有，D-101）：圆角同卡片，底 `--accent`，左边图标 `ImageOff`，中间 12 像素次要色的原因（垃圾邮件、发件人验证失败、名称与地址不符，或“外部链接图片默认不显示”），右边“显示一次”和“信任此发件人”（`title` 是地址；不能信任时没有）。显示以后是图标 `Image` 和“隐藏图片”，信任按钮还在。放不下时按钮换行。信任以后整条消失，焦点到卡片。
- 纯文本：15 / 1.7，最宽 74ch。HTML：iframe 占满剩下的高度；浅色主题贴边，上面一条 `--border`；深色主题左、右、下留 14，圆角 14（邮件总是白底，D-13）。
- 焦点：用 Tab 走进 HTML 邮件时，邮件四周有 2 像素 `--ring`，里面再一条 2 像素 `--background`，这样邮件是什么颜色都看得见。`iframe` 不匹配 `:focus-visible`，所以由 `message-frame.tsx` 判断：按了 Tab 以后窗口马上失去焦点，而 `iframe` 是当前元素；用鼠标点进去不显示。写信窗口的原文也一样。F6 到卡片时，卡片内侧有 2 像素 `--ring`。用盖在最上层、不接收指针的伪元素画，否则贴边的 iframe 会挡住它。

**换信的动画**：正文卡片下面垫一张同样大小、没有内容的“空白信纸”。它放在 `ReadingPane` 这一层，不在按会话重建的组件里，所以换信时一直在；`y` 和高度总是和收起时的正文卡片相同，不做动画，层级在正文卡片和后面的卡片之间。会话展开时隐藏。新的信从 `y` = ±44（往下选从下面来，往上选从上面来）、`s` .985、`o` 0 走到原位（`enter`）。旧的直接卸载，由空白信纸挡住，所以不会同时有两个 iframe，也不会闪出底板。方向由 `ListState.index` 前后比较得出，没有变化或不知道时按“往下选”。这只用在列表里换了一行时；会话里换一封见下面。

**没有选中邮件**：底板中间是蜂鸟标志（40% 不透明度）和一句说明，没有白卡片。**选中多行**：三张叠着的空卡片（和收起的会话一样的错位），最前面一张上写“已选 3 个会话”，下面是标记、归档、移动、删除的按钮。

**会话叠放**

规则和几何（`n` 封，新的在前；`PEEK` 9，`STRIP` 54，缩小一级 .035，都在 `deck.ts`，选中多行时的三张卡片也用它们）：
- DOM：`<ol>` 放除了最前面那封以外的邮件，每封是一条 `<li><button>`，里面是未读点、草稿标记、发件人、摘要、日期。容器（`relative isolate`）里直接有三个兄弟：`<ol>`（`z-index` 0，`isolate`，里面的层级不外泄）、空白信纸（1）、正文卡片（2）。**只有最前面的那封有正文和 iframe**，别的只有这一条，高 76（54 加上被下一张盖住的 22），圆角 20，底 `--background`，有 `--lift`。
- **页面里只有看得见的条**：499 条都放进去的话，展开的第一帧在 4 倍降速下要 400 毫秒。总在的是末尾一屏加 8 条（展开从那里开始）；滚动时加上看得见的和上下各 8 条左右；有焦点的那条和它的邻居也留着，否则焦点会丢、Tab 会跳过。每条的 `top` 由 React 设，`aria-posinset` 和 `aria-setsize` 说明是第几条、共几条。
- 第 `k` 条（从 1 开始，按顺序），`z-index` 是 `k`。次序任何时候都不变，所以不会跳。
- `n` 在会话读到之前用列表行的 `threadSize`，画出空的条；读到以后数量不同就直接换位置，不做动画，正在进场的卡片接着走。读到之前按的 O，读到以后才展开。
- **收起**：`back = min(n - 1, 2) × 9`。第 `k` 条离最前面有 `deep = min(n - k, 2)` 层，`y = back - deep × 9`，`s = 1 - deep × .035`，变换的原点在上边中间。只画最靠前的两条，`n - k > 2` 的到位后设 `visibility: hidden`，展开前恢复。正文卡片 `y = back`，高是容器高减 `back`。`<ol>` 设 `inert`，`scrollTop` 归零。
- **展开**：第 `k` 条 `y = (k - 1) × 54`，`s = 1`；`H = min((n - 1) × 54, max(容器高 - 200, 容器高的一半))`，取整。容器不到 400 高时各占一半，所以 `H` 不会是负数，正文也总看得见。正文卡片 `y = H`，`<ol>` 的高是 `H + 22`（最后一条要伸到正文卡片的圆角下面）。只有放不下时 `<ol>` 才滚动，一展开就滚到底，也就是最靠近正文的地方；窗口大小和邮件数量变化时，靠近正文的那几条留在原处。`<ol>` 比卡片宽 10，滚动条在卡片右边的空隙里，条的宽度（`100cqw`）不受它影响。
- **位置和变换分开**：条在页面里的位置是展开时的，正文卡片用 `top`，`motion` 只加上离那里还有多远。所以到位以后，除了收起时露出来的两条，都没有变换，不留下图层，也不会把字画糊。
- 正文卡片的高度每次只改一次：往下走时到位以后（`onRest`）才改，往上走时先改。iframe 因此只重排一次。
- 弹簧：正文卡片 `front`，其他 `fan`，每条晚 14 毫秒，最多晚 11 次，展开时从最靠近正文的开始，收起时相反。所有看得见的条都动（超过 40 条时都直接到位），不只是前 12 条，否则很高的窗口里剩下的几条会突然出现。
- **阴影**：会到最底下那一叠里去的条，一开始收起就在 150 毫秒里淡掉阴影（`data-flat`，画在 `::before` 上，只改 `opacity`），展开时晚 100 毫秒再淡入，否则十几层阴影叠在一起，边上会发黑。
- **选一封**：它成为最前面的，然后收起。正文卡片换成它的内容，从那一条现在看上去的位置和速度出发（`motion.adopt`，减去 `<ol>` 的 `scrollTop`）；原来那封变成 `<ol>` 里的一条，从正文卡片原来的位置和速度出发。焦点移到正文卡片。
- 焦点：按 O 或点按钮展开后，焦点到最靠近正文的一条；收起后到正文卡片。展开时按 N、P，焦点在阅读区才移到正文卡片，在列表里就留在列表里。Esc 只在焦点位于阅读区时收起，在列表里的 Esc 仍归列表；菜单和弹窗开着时只关它们。焦点在 HTML 邮件里时按键不会传出来，Esc 和 O 都不起作用，和其他快捷键一样。
- N、P 换到下一封、上一封，用同样的动画：后面的一封从那一叠里出来，盖在空白信纸上；两次间隔不到 150 毫秒就直接到位。展开时按它们，会先换再收起。换了列表里的行，新的会话总是收起的。会话来了新邮件，正在读的那封不换掉，展开着的话其他的让出位置。
- 展开时归档、移动、删除其中一封，仍然展开，下一封从它那一条的位置出来；从这时起它就是正在读的，之后来的新邮件也不会换掉它。只剩一封时收起，以后再来一封也不会自己展开。只归档一封时，它换了文件夹但仍在会话里（会话包括各文件夹的邮件），所以阅读区不动。
- 自动标为已读、“用户说过就不再自动改”的规则不变，`Message` 仍以邮件 ID 作 `key`。

### 15.12 移走邮件的动画（`src/fly.ts`）

归档、移动、删除成功后（`Shell` 的 `onRemoved`），一张**空白卡片**从正文卡片的位置缩小，飞进目标文件夹；同时行划走（15.10），下一封从 `s` .94、`o` 0 出现（`enter`，晚 80 毫秒）。
- 飞的是新建的空白卡片（圆角 20，底 `--background`，只写发件人和主题，深色主题下有一条细边，否则和列表分不开），不是真的那张：真的那张里有 iframe（U-4），而且已经换成下一封了。它 `position: fixed`、`aria-hidden`、`pointer-events: none`、`data-flying`，挂在 `document.body` 上，`z-index` 40（菜单下面，抽屉上面），到位后删掉。起点是正文卡片当时的 `getBoundingClientRect`。
- `x`、`y` 到目标的中心，`s` 到 .05（`fly`）；`o` 晚 0.2 秒开始到 0（`vanish`）。看上去到达时（0.42 秒，弹簧走完了 96%）目标 `s` 到 1.06 再用 `pop` 回到 1；接连飞来几张时只在最后一张到达时动一次。
- 目标（`targetOf`）：文件夹按钮带 `data-folder-id` 和 `data-folder-role`、`data-account-id`。账户是那封邮件的，不是打开着的。归档找 `archive`，Gmail 找 `all`（Gmail 归档就是留在“所有邮件”里；其他服务商没有归档文件夹时命令会失败，见 `moves.rs`）；删除找 `trash`；移动用文件夹 ID。找不到、被折叠或滚出侧栏时，用那个账户的标题；侧栏是窄条时，用“账户和文件夹”按钮；连标题也看不见就只在原地淡出。
- 只有当前这一行真的离开列表时才飞（15.10 的“行划走”）。多选、搜索结果、彻底删除：不飞，只有划走和下一封出现。命令完成之前用户已经换到别的行：也不飞，因为正文已经是别的邮件。会话里只移走一封时，列表的行不动，阅读区换到下一封。失败时什么都不动。
- 下一封的出现在 `useDeck` 里（正文卡片只有它能动）：`leave` 返回下一行的 `rowKey`，`ReaderHandle.expect` 告诉它哪一封是这样来的，换到别的就作废。两次换信间隔不到 150 毫秒时，下一封直接到位，和按住 J 一样。

### 15.13 提示条（`components/notices.tsx` 和各提示组件）

- 更新、没成功的改动、发件箱、没有文件夹的草稿、改标记或打开草稿失败，都在列表和正文下面的一行里（`Notices`，放在 `Shell` 里）。每个组件一张圆角 16 的卡片（`Notice`，`on-card`，底 `--list`），里面的多条仍是列表；卡片之间隔 6，左右和下边同列表、正文的卡片对齐。没有提示时不占高度。
- 整个区域最高是列表那一栏的 40%（含下边的 10），超出时整个区域滚动，滚动条在卡片右边的空隙里。各组件自己没有 `max-h` 和 `overflow`，不能有两层滚动条，由 `style-rules.test.ts` 守住。最小的 760 × 520 里五种提示都有时，列表看得见 3 行，正文卡片高约 180（主题占两行时）。
- 顺序：需要用户处理的在上：发件箱、没成功的改动、操作失败（无法打开草稿、改动没有成功）、草稿、更新。
- 有问题的一条左边有 `TriangleAlert` 图标（`ProblemIcon`，`--destructive`）。有问题指没有成功或不知道成没成功；还在自动重试的、没有文件夹的草稿和新版本不算。
- 出现时 `y` 从 24、`o` 从 0（`settle`）；高度直接变，不做动画。装卡片的那一层是 `overflow-clip`，否则正在上来的卡片会撑出滚动条。消失时没有动画。
- **列表和正文**：它们和提示区域总在 DOM 的同样位置，提示只改变它们的高度，所以列表的 `scrollTop` 不变，iframe 不重新加载。别给它们加会随提示变化的 `key` 或外层。
- **读屏软件**：`role="alert"`、`role="status"` 和以前一样。带文字的整个元素一次加进来，提示区域自己一直在；别的提示来去时，已有的不重新加入，所以不会再读一遍。同一个操作再次失败时，提示先消失再出现，会再读一次。区域是 `role="group"`，名字是 `notices.label`。
- **焦点**：有焦点的按钮没了（提示处理完了），焦点到提示区域本身，而不是下一个按钮，否则接着按 Enter 会点到别的东西；再按 Tab 是第一个按钮。一条也不剩时到列表，但不选中邮件。各提示自己更新，`Notices` 不会跟着渲染，所以用 `MutationObserver` 调用 `useKeptFocus` 返回的检查。点“重发”后焦点在“取消”，取消后回到“重发”。
- 操作失败的两条（改动没有成功、无法打开草稿，`ErrorNotice`）右边有“关闭”；下一次操作或最后一个账户删掉时也消失。
- `App.tsx` 的两条红色横幅（收不到事件、程序核心无响应）仍在最上面，右边留出窗口按钮。

**撤销的提示**（`components/undo-notice.tsx`）不在上面的区域里：每归档一封就出现一次，列表和正文不能跟着忽高忽低。它浮在窗口底部中间，离下边 20，层级 45，圆角 16，底 `--list`，`shadow-float`，最小高 44：左边一句“已归档 3 封”，右边“撤销”按钮（`soft`，小，图标 `Undo2`）。从下面 24 像素处淡入（`settle`），8 秒后消失；鼠标或焦点在上面时不消失，离开后重新计时。撤销以后换成结果，4 秒。外层的 `role="status"` 一直在，读屏软件才听得到。按钮带着焦点消失时，焦点回到列表。

### 15.14 弹窗和设置面板

**`Dialog`**（`components/dialog.tsx`）是原生 `<dialog>` 加 `showModal`（D-20），所有弹窗都用它，打开才渲染。
- `<dialog>` 本身铺满窗口、透明、没有内边距，也不做变换；里面依次是遮罩（`rgb(3 16 20 / .45)`，变量 `--shade`）、顶条的拖动区、面板、`<WindowControls />`（U-14）。遮罩不用 `::backdrop`，因为它的退场做不了动画。
- `kind="ask"`（默认，宽 416）、`kind="form"`（宽 480）：居中，圆角 22，内边距 22。出现：`s` .94、`o` 0 到原位（`pop`）；关闭：`o` 到 0、`s` 到 .97（`dismiss`），然后才 `dialog.close()`。
- `kind="sheet"`：见下。
- 高度最多窗口高减 64，只有内容区滚动，标题和按钮不滚；不能有两层滚动条，也不用 `sticky`，它会盖住得到焦点的内容（`style-rules.test.ts` 守住）。内容区下面还有东西时，底边 12 像素渐隐，否则输入框像被切断。
- **按钮**都放在 `<Actions>` 里，除了设置面板，每个弹窗都有。它写在弹窗内容的任何一层都行，所以状态留在自己的组件里；画出来在内容区下面，靠右，放不下就换行，要靠左的加 `mr-auto`。它在页面里不在 `<form>` 里面，所以提交按钮要写 `form={表单的 id}`。
- **移动**弹窗只有文件夹列表滚动，输入框不动，用 `hasOwnScroll`。列表不参加 Tab，方向键在输入框里用；“取消”总在。
- 内容之间隔 12，由 `Dialog` 给，组件里不写 `mt-*`、`mb-*`。很长的名字和地址在任何地方都能换行。服务器名称单独占一行，端口和加密方式在下一行，因为名称要和服务商给的核对，放在一行里会被切掉。
- **错误**用 `ErrorText`（账户的用 `Problem`），写在内容最后，出现时滚到看得见的地方。不放在按钮那里：服务器的说明可以很长，会把按钮挤出窗口。能怎么办的按钮（跳过发信测试）跟在错误后面。
- 初始焦点：面板里第一个能用的控件，单选按钮是选中的那个，折叠起来的跳过。由 `Dialog` 自己给，因为浏览器会把焦点给能滚动的内容区。
- 等结果时不能用的控件会失去焦点，用 `useFocusBack(isBusy)` 在结束后还回去。设置、关闭主密码以后，打开弹窗的按钮已经换成别的，焦点到新的第一个按钮。
- Esc：拦下 `cancel` 事件，走同样的退场。连按两次 Esc 时浏览器会直接关闭，`close` 事件的处理要能应付。点遮罩会关的只有设置面板和快捷键帮助，由属性 `closesOnShade` 指定，别的弹窗不关。
- **退场期间**弹窗已经不算打开：面板立即设 `inert`，`<dialog>` 标 `data-leaving`，`close` 只生效一次，所以“确定”不会点到两次；`shortcutFor` 忽略带 `data-leaving` 的弹窗。
  - 这时浏览器还不让弹窗以外的东西得到焦点，所以按下任何键都立即结束退场、还回焦点，再把这个键交给焦点所在的元素（`src/leaving.ts`）。一直按着没松开的键不算。
  - 不能等到退场结束的事写在 `onLeave` 里，弹窗里面的组件用 `useOnLeave`，例如取消正在测试的登录、“不退出”。
  - 不是用户自己打开的弹窗（点了链接、关窗时存不了、服务器端才知道要确认）可能在上一个退场时出现，用 `useAsked`：每个问题有自己的 `key`，旧弹窗关闭时不会清掉新问题。
- `motion.ts` 出错不能让弹窗关不掉：调用它的地方接住异常，直接关闭；1 秒后还没有到位也直接关闭。
- 出错界面里的“导出日志”用 `isPlain`，完全不经过 `motion.ts`。
- 用户还没有按过键或点过鼠标时按 Esc，浏览器不发 `cancel`，直接关闭，这时没有动画。
- 父组件直接卸载弹窗时马上消失，不等动画。

**设置面板**（`settings-dialog.tsx`，`kind="sheet"`，动画和拖动在 `components/sheet-motion.ts`）
- 贴着窗口底边，宽 `min(720px, 100% - 24px)`，高 `min(640px, 100% - 44px)`，圆角 26 26 0 0，底 `--sheet`。顶上 58 像素高的标题栏：中间一条 40 × 5 的横条，左边标题，右边关闭按钮；没有 `<Actions>`。初始焦点仍是内容里的第一个控件，不是关闭按钮。深色主题下面板有一条细边，否则和后面分不开。面板下面用阴影补出 64 像素同样的颜色，往上拖或弹过头时不露缝。
- 升起：`y` 从自身高度加 20 到 0（`sheet`）；遮罩同时淡入；`Shell` 的根元素 `s` 到 .95、`y` 到 14，圆角 24（`sheet`），露出 `--ground-deep`。圆角不逐帧改：开始时加上 `data-receded`，关掉后拿掉。关闭相反（`leave`），**遮罩消失就关掉弹窗**：这时窗口已经到位，面板已经看不见，等它完全停下还要约 0.2 秒，其间点窗口没有反应。
- 后退的是 `Shell` 里的一层（属性 `behind`），所有弹窗都在它外面。关掉弹窗之前先清掉它的变换：Windows 只在页面重新排版时记下拖动区，次序反了，拖动区会停在缩小时的位置。
- **从面板里打开的弹窗**在 DOM 里要排在它后面（`Shell` 里它是第一个弹窗），否则它的拖动区会盖住上面那个弹窗（15.7）。账户在里面被删掉后，焦点到“添加账户”。
- **拖动**：按住标题栏往下拖，面板完全跟手，窗口和遮罩按 `1 - y / 高度` 跟着变。往上拖有阻力：`y = -2 √(-d)`。松手时速度取最近 80 毫秒的平均；`y + v × 0.2` 超过一半高度就关闭，否则弹回（`r` 0.4，`d` 0.86），两种都带着松手的速度。监听器挂在 `window` 上，不用 `setPointerCapture`（效果图里它没有生效，指针离开标题栏拖动就断了）。`pointercancel` 等于松手；没收到松手的事件时，下一次移动没有按着键也算松手。升起或弹回的途中可以抓住它。拖动中按 Esc，从当时的位置关闭，指针不再起作用。
- 内容：分组标题 13 / 600 / 次要色；每组是一张圆角 18 的卡片（底 `--group`，浅色主题有 1 像素 `--border`），行高至少 46，行之间有分隔线，左边标签和说明，右边开关、分段或按钮，放不下就到下一行。
- 分组依次是外观（主题、语言用分段；“按会话显示”）、写信（字体、字号）、**签名**（每个账户一行：地址，下面是签名的文字，一行，截断时 `title` 是全部，没有时写“没有签名”；按钮是“修改”或“添加”，打开签名的弹窗；没有账户时没有这一组）、**账户**（每个账户一行，标签、地址、状态、“修改”打开原来的账户设置；最后是添加账户）、邮件图片（“自动显示图片”；有信任的发件人时，下面是名单，每个有“移除”）、通知、后台运行（含“退出 Colimail”）、更新、主密码、日志。改了立即生效。
- **签名的弹窗**（`kind="form"`）：标题“签名”，账户的地址，编辑器（光标在末尾），两个开关，“关闭”。它排在设置和账户设置后面。账户设置里只有一行，和上面的一样。
- 侧栏底部是“设置”和“快捷键”。

### 15.15 写信窗口（`src/compose/`）

- 顶条（底板，56，`DragArea`）：发送（`ground`，带文字）、添加附件、打开主窗口、丢弃；右边是保存状态（`Progress`，还没有要保存的时没有它，13，窗口窄于 600 时 12，次要色，最多三行，再长就截断，`title` 是全文；文字左对齐，右对齐时 Chromium 不画省略号）。保存失败时状态只写“保存失败”（`--destructive`），完整原因在信纸顶上（`role="alert"`），一直留到有一次保存成功，否则边写边失败时它会不停地出现又消失。文件拖进来时整条不是拖动区，元素还是同一个，按钮不丢焦点。正在打开和打不开时，是同样的顶条和一张信纸。
- **信纸**（`on-card`，圆角 20，左右各留 10）：发件人、收件人、抄送、密送、主题各一行，最小高 42，左右内边距 22，标签宽 56，行间 1 像素 `--border`。**当前的一行**下边框换成 2 像素 `--ring`（`focus-within`，U-9）；光标在正文里时，是工具栏的下边框，否则一直有个框围着正在写的信。主题 15 / 600。然后是附件、工具栏、正文。
- 抄送和密送分开出现：有抄送就显示抄送；“密送”是收件人右边的文字按钮，点了才出现那一行（`h` 从 0 到 42，`settle`，到位后清掉 `height`）。地址多时行会变高，最高 112，再多就在行里滚动。没有抄送时，按钮是“抄送 / 密送”，一起出现；草稿只有密送时，按钮是“抄送”。按钮排在行尾，不盖住地址。已经填了的总是显示。
- **窗口矮的时候**：正文最小高 120。放不下时，提示、字段、附件、工具栏和正文一起在信纸里滚动，顶条不动；放得下时只有正文滚动。由 `pile.ts` 量出来，写在信纸的 `data-together` 上，切换时文字留在原处，编辑器的元素不变。回答用户的提示（不能发送、图片不能用）出现时滚到看得见的地方。最小窗口 480 × 480，原文收起、有抄送时正文约 160 像素高。
- **工具栏**（`toolbar.tsx`，P5-25、P5-26）总是一行，按宽度分三档（`LINES`：920 以上、720 以上、更窄），放不下的在最后的“更多”里（`REST`）。加按钮时两处都要放，`Compose.test.tsx` 检查三档合起来都是同样的功能。“插入签名”（图标 `Signature`）720 以上在工具栏里，包括窗口打开时的 780，“清除格式”因此在 920 以下进“更多”；更窄时在“更多”里。发件账户没有签名时，它的名字是“编写签名…”，打开主窗口里的签名弹窗；写信窗口再得到焦点时重新读签名，不会自己插入。
  - 字体和字号是有底色的药丸，写着现在的值，选中的文字不一致时空着；弹出的面板（`panels.tsx`）上面是输入框，下面是列表。字体分最近使用、中文、西文，每种用自己的样子显示，输入后按中文名和英文名找。字号可以输入 6 到 96 的整数。
  - 颜色、对齐、表格是面板；光标在表格里时，表格的面板换成增删行列。格式刷按下后，正文的光标变成 `copy`，下一次在正文里选中的文字得到格式，Esc 取消。
  - 面板打开时，正文里选中的部分用 `--selected` 标出来，因为焦点在输入框里时浏览器不显示。
  - 选中图片时，图片左上角有小、中、原始（`picture-size.tsx`）。
- **地址建议**（`suggestions.tsx`）：在这一行下面，左边和输入框对齐，最宽 440，底 `--background`，`rounded-menu`，`shadow-float`，层级 50，挂在页面最后，不被信纸裁掉；下面放不下时在上面。每行高 32：名字，后面是次要色的地址，名字最多占一半，地址总看得见。选中的底 `--selected`，焦点一直在输入框里（`combobox`）。上下键选，Enter 或 Tab 用，Esc 关掉直到再输入，Shift+Delete 或鼠标移上去出现的 × 不再建议。没有动画，因为每输入一个字都会变。输入法组字时不查。
- 地址块：药丸形，高 28，底 `--selected`；无效的是 `--destructive` 的边框和文字，双击、Delete 等键不变。
- 大小、草稿来源、图片这些提示是信纸顶上圆角 16、底 `--accent` 的小条（`hint.tsx`），有问题的带 `TriangleAlert`。拖放的提示位置不变，圆角 20，虚线 `--ring`。
- **原文**（`quote.tsx`）是压在信纸下边的另一张卡片。信纸的高和原文的位置只由 `pile.ts` 的 `usePile` 写（U-3）。设 `P` 为两张卡片共用的区域的高，`Q = round(P × .46)`。
  - 收起：露出 48 像素的头（标题、展开、转为可编辑文字、不带原文），`s` .965。信纸高 `P - 48 - 8`。
  - 展开：原文 `y` 到 0、`s` 到 1，高 `Q`；信纸高 `P - Q - 8`。没有原文时信纸高 `P - 10`。弹簧用 `sheet`；窗口改变大小时直接到位。
  - 原文卡片在信纸上面（`z-index`）。展开时原文先滑上来，到位后再改信纸的高度；收起时先把信纸改高，原文再滑下去。所以编辑器只重排一次（U-6）。信纸变矮时，原来看得见的光标仍然看得见。
  - 点标题展开和收起不拿走焦点，正文里可以接着写；用键盘按时焦点留在标题上。F6 到原文时焦点在标题。原文里有焦点时收起，焦点到标题。
  - 头里的标题：原文里有外部图片时，收起的头在标题右边放图片图标和“外部链接图片”（窗口窄于 600 时只有图标），`title` 和按钮的说明（`aria-describedby`，指向标记自己；指向收起的内容时 Chromium 读出来是空的，因为它是 `inert`）是 `quote.remotePictures` 全文“外部链接图片默认不显示”；展开后这句在内容里，12 像素次要色，头里不重复。因为回复默认收起，不放在头里用户可能看不到就发出去了（U-13）。窗口第一次打开时有 `origin`，写“原文，发件人，日期”；重新打开的草稿没有这些数据（引擎只在 `is_new` 时给），只写“原文”。不为它改引擎。
  - 回复时默认收起；新的转发，`P` 不小于 560 就默认展开，否则收起；重新打开的草稿都收起。收起时正文部分 `inert`，但 iframe 一直在（U-4）。
  - 移除原文后，下面是一条高 44 的提示和“恢复”，信纸高 `P - 44`；焦点在这两个按钮之间跟着走。`onPointerEnter` 那段代码防止 iframe 吞掉拖放的文件，不能去掉。
  - 深色主题下，原文的 iframe 左右留 12，圆角 14。
- 发送时没有动画：命令成功后 Rust 马上关窗，不为动画推迟。

### 15.16 解锁、空状态、出错

四个界面都用 `components/state-page.tsx` 的 `StatePage`：整个窗口是底板，顶上是 `TopBar`（56 高的拖动区），中间是蜂鸟标志（64 × 54）和它下面的一张卡片（宽 400，圆角 26，内边距 28，`on-card`），放不下时整块滚动。标题居中，下面可以有一句（`about`）；出错界面加 `isAlert`，让读屏软件读出标题和这一句。卡片里各项用 `gap` 隔开，不用 `space-y`，它会给藏起来的内容留位置。**只有文字居中**，不要在卡片上写 `text-center`：里面打开的弹窗会跟着居中。`StatePage` 不引用 `motion.ts`，卡片的动画在 `components/card-motion.ts`。

- **解锁**（`lock.tsx`）和**数据打不开**（`start-failed.tsx`）：卡片出现时 `y` 从 24、`o` 从 0（`enter`）。密码错误（只有 `wrong_password`，没填和别的错误不算）时卡片左右晃一次：`motion.to` 给 `x` 目标 0、初速度 900，弹簧 `shake`；实测最远约 22 像素。“忘记密码”展开后滚到看得见的地方。
- **出错**（`error-boundary.tsx`）没有任何动画，不调用 `motion.ts`，包括里面的“导出日志”（`isPlain`）。`error-boundary-motion.test.tsx` 把 `motion.ts` 的函数全部换成会抛异常的来检查。这时解锁、打不开、欢迎界面自己会出错，换成出错界面。`motion.ts` 在加载时就抛异常的话，整个脚本不会运行，什么也显示不了；它的顶层只登记一个事件。
- **还没有账户**（`components/welcome.tsx`，由 `Shell` 显示）：不显示列表、搜索、分隔条和侧栏，窄窗口里也没有窄条和抽屉。卡片里是“欢迎使用 Colimail”和“添加账户”。“设置”和“快捷键”在窗口左下角，和侧栏底部同一个 `SettingsBar`；提示条（例如新版本）在最下面。
  - 账户还没读出来时只有底板，免得闪一下别的界面；读取失败时显示平常的界面，那里有说明。
  - 出现时焦点在“添加账户”。最后一个账户是在弹窗里删掉的，就等弹窗都关了再给；添加第一个账户后，焦点到侧栏或窄条。最后一个账户没了，搜索的内容也清掉。
- **空文件夹**是列表卡片里的 `panes/Empty.tsx`（15.10）。

### 15.17 有意和效果图不同的地方

| 效果图 | 实现 | 原因 |
|---|---|---|
| 会话里每封都是完整的卡片 | 只有最前面的有正文，其他只有一条 | 每封一个 iframe 太重，会话可以有 500 封 |
| 换信时旧的卡片往上走、淡出 | 旧的直接消失，下面垫空白信纸 | 不同时留两个 iframe，自动已读也不会算错 |
| 归档时整张卡片飞走 | 飞的是空白卡片 | iframe 一移动就重新加载 |
| 写信时原文从信纸后面抽出来，信纸同时变矮 | 原文从下面滑到信纸上面，信纸最后才变矮 | 每帧改高度会让编辑器反复重排 |
| 发送时信纸飞走 | 没有 | 不为动画推迟关窗 |
| 展开会话按 Enter | 按 O | Enter 在列表里是打开草稿，在按钮上是点击 |
| 会话的卡片放不下时变窄，每条不到 54 | 每条总是 54，放不下就滚动 | 500 封时每条不到 1 像素 |
| 窄窗口的侧栏只有第一个账户的文件夹 | 窄条加抽屉 | 否则到不了其他账户 |
| 账户默认只展开第一个 | 默认都展开 | 不把用户现在看得到的藏起来 |
| Windows 按钮宽 44 | 46 | 系统的惯例 |
| （没有画）从窗口上方直接把文件拖到写信窗口的顶条上 | 不接收，经过顶条碰到下面的内容就接收，之后再移回顶条也可以。用户试过，认为可以（2026-12-23） | Windows 不告诉页面标题栏区域里的事（15.7） |

### 15.18 怎么验证

- **自动检查**：CLAUDE.md 的“前端”三条，改了 Rust 再加“v2”三条。新的组件测试只测行为和 `aria`，不测类名；规则类的用一个测试读源码：没有 `font-medium`，组件里没有颜色值，`motion` 以外没有 `requestAnimationFrame` 写样式。
- **构建版**：`npm run tauri build -- --debug`（`apps/desktop/`），然后 `bash .dev-data/ui-design/tools/stage.sh up`：起 Dovecot、造三个账户的虚构邮件、在隐藏桌面上启动，DevTools 端口 9333；`stage.sh app` 再起一个空数据目录的（9334）；`stage.sh again` 用最新的构建和同样的数据重新启动；`stage.sh down` 只结束它自己启动的，并清掉数据和钥匙串条目。前两步约 1 分钟，放在后台跑。脚本不在时，按第 11 节“在构建版里测试”自己做。**不要用 `.dev-data/real`，不要碰 `target/release`。**
- **窗口**：`tools/native.py` 在隐藏桌面上问 Windows 某一点是什么（标题栏区域、缩放边、页面），也能改真实窗口的大小、关窗，用法写在文件开头；脚本里用 `nat.mjs`。拖动区要用真实的窗口大小测，DevTools 模拟的大小不算。`n1.mjs` 到 `n6.mjs` 是 P5-11 的：三种大小和 1000 到 1720 的溢出、拖动区、折叠（流畅度、打断、慢放截图）、文件夹和状态、重启断网和删账户（会停测试容器，之后要重新 `up`）、键盘；`many.py` 给第三个账户加 60 个多层文件夹，`trace.mjs` 看一帧的时间花在哪里。双击要先发 `click` 再发 `dbl`，只发 `dbl` 不起作用。`x1.mjs` 到 `x6.mjs` 是 P5-12 的：换宽度、拖动区、溢出和截图，窗口边，抽屉的键盘、菜单、弹窗和文件夹，动画（`quick` 只试打断），断网和被拒绝（会停测试容器，加 `refused` 就不停），伪造的 macOS；先跑 `many.py`。`w1.mjs`、`w5.mjs` 到 `w9.mjs`、`w18.mjs` 是 P5-10 的检查：窗口和拖动区、弹窗、写信窗口、出错的各种状态、退场中的点击和按键、动画、键盘。写信窗口没关掉时，它们会对错窗口。
- **全部文字的截图**：`tools/g1.mjs main|write|empty` 把每种状态截到 `texts/ui/`，并记下每条文字的位置（要先从 `zh.ts` 更新 `texts/zh.json`）；`texts/make_ui.py` 用它们做 `texts-new-ui.html`。`tools/g2.mjs` 抽查英文深色，并找出截断的文字、空的段落和指向不存在元素的 `aria-*`。
- **操作和截图**：`tools/cdp.mjs`（连接、点击、按键、截图、换主题和语言），用法看同目录的 `s1.mjs` 到 `s8.mjs`。P5-13 的：`y1.mjs` 截图和溢出，`y2.mjs` 底色、划走和来新邮件（位置、流畅度、打断，加 `film` 是慢放截图），`y3.mjs` 归档时长的任务花在哪里，`y4.mjs` 归档八封时的帧（旧版本也能用），`arrive.py` 在测试服务器上放新邮件，`bench/` 是 50 万封的测量（放回 `.dev-data/<目录>/` 里，旁边要有 `before/`、`after/` 两份程序和 `data/`）。P5-14 的：先跑 `samples.py` 放几封样本 HTML 邮件，`z1.mjs` 是真实窗口大小下的截图、溢出和拖动区，`z2.mjs` 是换信（iframe 的个数和加载次数、流畅度、打断、自动已读、焦点，加 `film` 是慢放截图），`thread.py` 放一个新会话，`z3.mjs` 用它试顶条和“更多”菜单，`z4.mjs` 看最宽的顶条放不放得下。P5-15 的：先跑 `decks.py` 放 2、3、5、30、500 封的会话，等后台下载完再量流畅度；`v1.mjs` 把每张卡片的位置和纯函数的公式比较，并试各种大小、打断和 iframe 的加载次数，`v2.mjs` 是流畅度（后面写降速的倍数），`v3.mjs` 是慢放截图，`v4.mjs` 后面写 `shots`、`keys` 或 `remove`，是真实窗口大小的截图、键盘、归档和删除其中一封（会改掉那两个会话）。P5-16 的：先跑 `decks.py 2 3 5 30`，`u1.mjs` 后面写 `targets`（每一种目标和不飞的情况）、`ten`（连按 10 次、打断、减少动态效果）、`smooth` 或 `film`（慢放截图），会移走很多邮件，每次用之前重新 `up`。P5-17 的：先跑 `decks.py 2 5 30` 和 `u.py 60`，`r0.mjs` 在页面里伪造五种提示，`r1.mjs` 后面写 `shots` 是真实窗口大小的截图、对齐和滚动条，`r2.mjs` 后面写 `stay`（列表的位置、iframe 的加载次数、展开的会话）、`keys`（键盘、每个按钮、读屏内容）或 `smooth`，`r3.mjs` 是有提示时归档的起点和落点（会移走几封），`r4.mjs` 是焦点框和慢放截图。P5-18 的：`q0.mjs` 列出每一种弹窗、怎样打开它，返回值在页面里伪造；`q4.sh copies` 再起三份程序（复制的数据），`q4.sh look <目录>` 四份同时跑 `q1.mjs`，约一分钟，每种弹窗检查 820 × 640 和 480 × 480 并截图（先在大窗口里引发错误再缩小的两种会报“error not in view”，由下一条的 `small` 检查）；`q2.mjs` 后面写 `small`（在小窗口里出错）、`keys`、`write`（写信窗口）、`edges`（真实窗口大小和拖动区）或 `real`（真的设置、修改、关闭主密码，只能用 `stage.sh app` 的空数据，`PORT=9334`）。P5-19 的：先 `decks.py 2 5` 再 `q4.sh copies`，用 `NAME=copy1 PORT=9335` 这样选一份程序，`t1.mjs <目录>` 后面写 `shots`、`drag`（每种拖动、打断、iframe 的加载次数）、`accounts`（从面板打开的每个弹窗、改主题和语言）或 `native`（拖动区），可以四份同时跑；`t2.mjs <目录>` 后面写 `keys` 或 `smooth`（单独跑）；`t3.mjs <目录>` 真的修改、删除、添加一个账户，只用在副本上。P5-20 的：`c0.mjs` 打开写信窗口；`c1.mjs <目录>` 是三种大小的截图；`c2.mjs` 后面写 `motion`（iframe 加载和编辑器重排的次数、组字、打断）、`small`（480 × 480）、`native` 或 `keys`；`c3.mjs` 后面写 `drops`（拖文件到每一处）、`hints`（每种提示）、`smooth` 或 `lines`（后两种单独跑）；`c5.mjs` 是组字时的按键和保存、弹窗、打不开；`c7.mjs` 是有外部图片的原文（先跑 `samples.py`）；发信是 `smtpd.mjs 9465 <目录>` 收信，另建一个数据目录 `stage/send`，用 `mail-cli` 加账户 `writer@northquay.example`，`c4.py put` 放原信，`stage.sh app send` 启动，再跑 `c4.mjs`。P5-21 的：`stage.sh app` 之后，`PORT=9334 NAME=empty node k1.mjs <目录>` 是每种状态在四种大小下的截图和排版（约 3 分钟，后面写状态名可以分开跑），`k2.mjs <目录>` 用 `stage.sh up` 的数据看空文件夹和写信窗口出错；`k3.mjs` 后面写 `smooth`（单独跑）、`accounts`（真的添加和删除账户），或依次写 `password`、`locked`、`over`、`failed`，后三个之前各重新启动一次，`failed` 之前先删掉那份数据的 `data-key` 条目，这四个只能用 `stage.sh app` 的空数据；`k4.mjs` 要用 `motion.ts` 会抛异常的构建，它真的导出日志（`savedlg.py` 填系统的保存窗口）。P5-22 的：`p1.mjs` 后面写 `main` 或 `empty`，给 `current/` 的每一张拍一张同名的新截图（最后会停一次测试容器，邮件就没了，之后要重新 `up`）；先跑 `decks.py 2 5 30`、`u.py 60`、`decks.py add 5`、`decks.py add 30` 和 `q4.sh copies`，再 `p2.sh settings drawer deck widths` 四项同时跑（另有 `fly`；`last` 真的删掉全部账户，之后几份副本都登录不了），看各部分的接缝：提示、飞行、抽屉、展开的会话和设置面板同时出现；`p4.mjs` 是各种大小、语言和主题下的写信窗口；`p3.mjs <程序>` 是第 11 节的桌面冒烟测试，约 1 分钟，中途失败时用 `smoke-clean.sh` 清理；`p5.mjs` 量启动时间和内存。改动前的截图在 `.dev-data/ui-design/current/`，名字和 `s*.mjs` 里一致；改动后的存到 `.dev-data/ui-design/after/<任务编号>/`，用 `tools/sheet.py` 拼成对比图，用 `SendUserFile` 发给用户。窗口 1200 × 800、820 × 640、1720 × 1000，浅色中文和深色英文都要。
- **写信编辑器**（P5-25）：`bash ed.sh [程序]` 起 Dovecot 和收信的 `smtpd.mjs`，用两个数据目录走一遍写信、草稿、发送，并比较发出的 HTML，约 40 秒，自己清理。`bash clip.sh <空目录>` 用真实的按键和剪贴板测粘贴：程序在一个单独的窗口站里运行（`clip.py`），那里有自己的剪贴板，不会动用户的；窗口都算不可见，按键用 `PostMessage` 发。`real-ed.sh` 用真实账户互发，**每次都要用户同意**，不打印地址。
- **邮件里的图片**（P5-23）：`pictures.py` 放几封可疑的和正常的邮件，再 `stage.sh again` 同步垃圾邮件文件夹，`pictures.mjs <目录>` 检查哪些图片真的被请求并截图。邮件的 iframe 在 DevTools 里是单独的目标，主页面的 `Network` 事件里看不到它的请求。
- **右键菜单**（P7-1）：`bash menu.sh up <空目录>` 在单独的窗口站里启动（用法在文件开头；`menu.py` 发真实的鼠标、按键并读写那里的剪贴板，`menu-lib.mjs` 是共用的函数）。`menu-1.mjs` 到 `menu-10.mjs` 依次是：请求里有什么、命令和焦点、结束的方式、图片和粘贴、全选、键盘和位置、退出（要 `HIDDEN=1`）、拼写建议、缩放和建议的替换、连续 20 次。它们要用打了补丁 `menu-p7-1.patch`（基于 `93d0316`）的构建，靠里面的 `window.probe`；实验代码没有提交。
- **动画的流畅度**：构建版里触发动画，用 `requestAnimationFrame` 记每帧间隔，正常速度和 `Emulation.setCPUThrottlingRate` 4 倍降速各一次。标准：4 倍降速时 95% 的帧不超过 16.7 毫秒，最长不超过 50 毫秒。参考值：带 HTML 邮件的圆角卡片平移缩放，4 倍降速时 95% 是 6.4 毫秒（2026-12-23，本机，debug 构建）。只算元素的样式真的在变的那些帧，动之前的一帧另记：切换主题或语言时，整页重排样式在 4 倍降速下本身就要 30 到 75 毫秒，关掉动画也一样，它落在滑动开始之前。写法可参考 `tools/motion.mjs`；在 Edge 里跑页面时必须带 `--guest`，否则会登录用户的微软账户。
- **打断**：每种动画都试：做到一半反过来做、快速连按 10 次、做到一半换主题或改窗口大小，最后的位置、焦点和 DOM 与没有动画时一样。
- **键盘**：不用鼠标走一遍；每一步都看得见焦点。
- **没有 CSP 报错**：重新加载页面后看 `Log.entryAdded`。
