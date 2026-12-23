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
arrivals(message_id, is_announced)  -- 新到的邮件，见第 8 节“新邮件通知”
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
- 删除就是移到“已删除”。已经在“已删除”里、或账户没有这个文件夹时才彻底删除，存储层要求调用方明确传入 `for_good`，否则不动。等待期间邮件内容还留着，因为服务器可能拒绝。
- **Gmail** 的文件夹是标签：归档是去掉收件箱标签（移到“所有邮件”）；移到“已删除”或“垃圾邮件”会离开全部标签，发一次就够；在“所有邮件”或“已加星标”里操作时，实际替换的是它的收件箱标签或别的标签，免得去掉星标。没有“已删除”文件夹时不能删除，因为那样只会去掉标签。
- 别处有相同的副本时，只动用户正在看的那个文件夹里的；从搜索结果里操作时没有这个信息，全部副本都动。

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
- **没有草稿文件夹**：新建一个 `Drafts`（走文件夹的操作队列）。失败过就不再建，Gmail 上也不建（是用户把它隐藏了）。这时草稿只存在本机，显示在主窗口顶部（`stray-drafts.tsx`），直到用户在账户设置里选了文件夹。
- **别的程序写的草稿**：打开时读进 `drafts`，不修改就关窗，什么都不变。原有的附件会保留；编辑器表示不了的格式和远程图片会丢，窗口里先说明，第一次替换时把原来那封移到“已删除”，不彻底删除。没有“已删除”文件夹时，原件留在草稿文件夹里。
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
- `Date` 是点发送的时间，带本机时区。中文域名转成 punycode；`@` 前面有非 ASCII 字符的地址不能发（SMTPUTF8 支持的服务器太少），在窗口里显示为无效。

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
- `unknown`：反复同步“已发送”（Gmail 加上“所有邮件”）和收件箱（发给自己的），间隔从 10 秒倍增到 1 小时。找到就算已发出；找不到不说明没发出，由用户决定：再发一次（同一封，同一个 Message-ID）、当作已发出、改回草稿。改回草稿时换新的 Message-ID，否则收件人的程序可能把改过的当成重复的丢掉。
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
5. 远程图片默认拦截，每封邮件单独放行，不记住。放行时由 Rust 代取（`mail-proto` 的 `pictures.rs`），经邮件协议返回，禁止访问本机和内网地址：每次跳转都先解析域名、检查全部地址，再只连检查过的地址。不带 Cookie、Referer 和程序名。内嵌的 `cid:` 图片也改写成邮件协议的地址。返回的图片按内容判断类型，不是常见位图就当作不存在。

邮件协议的路由在 `mail-engine` 的 `view.rs`：`/message/<ID>`（加 `?remote` 显示远程图片）、`/picture/<附件 ID>`、`/draft/<图片 ID>`（草稿里的图片）、`/quote/<草稿 ID>`（草稿引用的原文）、`/remote?<编码后的地址>`。外壳（`message_view.rs`）只加响应头。邮件始终按浅色显示，深色主题下也是白底，因为多数邮件是按白底设计的。

**不带 sandbox 时，自定义协议页面里的脚本能直接调用 Tauri 命令**（Windows 上实测），因为 Tauri 把自定义协议当成本地来源。所以绝不能在没有 sandbox 的窗口或 iframe 里打开邮件协议，也绝不能同时给 `allow-scripts` 和 `allow-same-origin`。

**链接：**
- 清洗时把链接改写成 `/link?<编码后的地址>`，设 `target="_blank"`，并用 `title` 显示真实地址。只有 `#` 开头的页内锚点例外，相对地址的链接去掉 `href`。**浏览器不能知道真实地址**：Chromium 在鼠标按下时就会连接链接的服务器，那时用户还没确认（P2-4 实测，D-23）。
- 点击会触发 Tauri 的 `on_new_window`。处理函数一律返回 `Deny`，解出真实地址后用 `link` 事件交给界面，确认框显示真实域名，用户同意后才由系统浏览器打开：只允许 `http`、`https`、`mailto`，并拒绝应用自己的来源（`tauri`、`ipc`、邮件协议，以及 Windows 上对应的 `*.localhost`）。
- `on_navigation` 也要设置，只放行应用自己和邮件协议。Windows 上它收不到 iframe 内的跳转，不能单靠它拦链接。

**附件**（`files.rs`）：打开时先在数据目录的 `opened/<账户 ID>/` 下写一份只读的明文副本，再交给系统程序，下次启动时删掉。只有 `mail-render` 的 `is_viewable` 列出的文档和媒体类型能直接打开，其他（程序、脚本、HTML、带宏的文档、压缩包）只能保存。写出的文件带“来自互联网”标记（Windows 的 `Zone.Identifier`，macOS 的 `quarantine`）。正文没有显示的内嵌图片也列在附件里。

**写信（D-39 到 D-41）：** 粘贴的内容也可能来自攻击者。
- 粘贴和拖入的 HTML 由 `src/compose/paste.ts` 处理：用 `DOMParser` 解析（不执行脚本、不加载任何东西），再按白名单重新生成，不是从原文里删东西。脚本、样式、远程图片、表单等都不会带进来，链接只留 `http`、`https`、`mailto`。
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
- **浏览器登录成功不代表能收信。** Outlook.com 默认关闭 IMAP，此时授权和取令牌都成功，但 IMAP 服务器拒绝登录（2026-12-21 真实账户实测）。用户要在 Outlook 网页版“设置 → 邮件 → 转发和 IMAP”里打开“允许设备和应用使用 IMAP”，再重新登录。所以 Outlook 账户处于 `login_refused` 时，侧栏和账户设置会提醒用户检查这个开关；添加 Outlook 账户后，对话框会等到服务器的第一次回应，被拒就在原处提醒（`account-form.tsx` 的 `mayLackImap`）。拒绝也可能有别的原因，所以只说“请检查”。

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
- 发信服务器的错误码都以 `outgoing_` 开头，界面据此提供“跳过发信测试”。账户状态对界面仍是 `login_required`，服务器拒绝登录时 `code` 是 `login_refused`，登录失效时为空。`ApiError.serverText` 是服务器对拒绝的说明，只给用户看，不进日志。
- 接口层在 `mail-engine` 的 `api.rs`（`Api`），桌面端的命令只是转发，没有逻辑。
- 邮件列表按位置取，`Mailbox` 指定一个文件夹或全部收件箱，`conversations` 决定一行是一封邮件还是一个会话：`query_messages(mailbox, conversations, offset, limit)` 返回这一段和总数（同一个读事务，两者一致）；`query_message_ids` 返回一段位置上的 ID，Shift 和 Ctrl+A 多选时用，不限条数。`query_search` 返回最多 1 万个 ID 和 `hasMore`，再用 `query_rows(ids)` 读看得见的那几页。
- `query_conversation(message_id)` 返回这封邮件所在会话的全部邮件，新的在前，最多 500 封。
- 打开未下载的正文时立即返回 `downloading`，在后台下载；完成后由事件通知，失败时发 `download_failed`。同一封邮件同时只下载一次。
- `action_mark(targets, mark, value)` 改已读或星标，写完本地库就返回。`Targets` 是一组邮件 ID，或一组会话 ID 加所在的 `Mailbox`，后者由 `threads::to_change` 换成邮件（D-32）。
- `action_move`、`action_archive`、`action_delete` 也只写本地库。没有合适的文件夹时返回 `folder_unavailable`。`action_delete` 发现有邮件会被彻底删除时什么都不做，返回 `confirm` 和封数，界面问过用户后再带 `for_good` 调用。
- `action_create_folder`、`action_rename_folder`、`action_delete_folder` 同样只写本地库。名字不能用、重名、文件夹不能改时立即返回错误。删除前界面先调 `query_folder_deletion`，得到子文件夹数和邮件的去向（移到已删除、留在所有邮件、彻底删除），问过用户再删。`FolderView` 的 `canChange` 和 `canContain` 决定菜单里有哪些项。
- `query_folder_choices` 列出可以指定文件夹的用途（归档、已删除、垃圾邮件、已发送、草稿），各有用户选的和自动找到的；Gmail 返回空列表。`action_choose_folder` 只写本地库，不告诉服务器，传 `null` 就是恢复自动。没有归档文件夹时，归档返回 `no_archive`，提示用户去账户设置里选。
- `query_failures` 列出服务器没有接受、已经撤销的改动，`action_retry_failure` 重新入队，`action_dismiss_failure` 删掉记录。失败记录有变化时，事件里会有它的账户 ID。
- 正文的 HTML 不经过命令传给前端，清洗后由单独的协议提供（第 7 节）。

- 写信：`action_compose(account_id)` 打开一个写信窗口，`action_edit_draft(message_id)` 打开草稿，已经开着就切换过去。`action_answer(message_id, kind)` 打开回复、全部回复或转发的窗口，不等下载；草稿不能回复。`query_stray_drafts` 列出没有文件夹可放的草稿。其余命令只在写信窗口里有效，按窗口标签（`compose-<编号>`，编号只在进程内有效，由 `compose.rs` 对应到草稿）认出是哪一封：`query_composition` 返回窗口要显示的内容，正文没下载时返回 `downloading`；`action_save_draft` 写进磁盘后才返回；`query_draft_state` 说明服务器有没有最新版本；`query_quote` 返回引用的原文，只用来放进正文；`action_add_picture` 用二进制请求体接收图片并返回 ID；附件的命令见下；`action_close_composition` 保留草稿并关窗，`action_discard_composition` 删掉草稿并关窗。`action_show_mailbox` 把主窗口放到前面，关掉了就重新打开。

- 附件（`mail-engine` 的 `files.rs`，D-58）：`action_pick_files` 由 Rust 打开选文件的窗口，返回每个文件的名字、大小和一个 ID，或者不能添加的原因；**页面从不提供路径，也得不到路径**。拖放和粘贴的文件用 `action_start_file` 登记，再用 `action_add_file_part` 按顺序传二进制内容，每段 2 MB。两种最后都调 `action_finish_file`：读完、写成加密文件，在一个事务里加进草稿，草稿的版本加一。`action_cancel_file` 随时取消。没加完的只在内存里，进程结束就没有了；事务之前写好的加密文件由每小时的清扫删掉。单个文件最多 100 MB。`action_open_draft_file` 和 `action_save_draft_file` 与阅读区的附件规则相同。
- `query_draft_state` 和 `action_save_draft` 的返回值里有整封邮件的大小和上限。

- 发送：`action_send_composition` 存草稿、放进发件箱、关窗，不等服务器；没有收件人、有无效地址、还有文件没加完（`files_pending`）或太大（`message_too_large`）时返回错误，窗口继续。`query_outbox` 列出还没发出和需要用户处理的邮件，`action_retry_sending` 再发（或再存副本），`action_edit_unsent` 取出来打开写信窗口，`action_confirm_sent` 当作已发出，`action_dismiss_copy` 不要副本了。发件箱有变化时，事件里会有它的账户 ID。发件箱里还有这个账户的邮件时不能删除账户。

**变更事件**
- `mail-store` 在写连接上装临时触发器，记下每次写入改动的账户、文件夹和邮件，提交后通知订阅者（`Store::subscribe`）。同步、下载和以后的操作队列都不用自己报告。同步游标、缓存使用时间这类看不见的改动不算。
- `Api::events` 把变化合并约 100 ms 再发出，账户状态的变化也算作账户变化。事件只有 ID，前端据此让 TanStack Query 重新读取（`apps/desktop/src/queries.ts`），不在事件里传数据。一次改动超过 1000 封邮件时只说“很多”，前端重读全部邮件相关的查询。
- 窗口要有 `core:event:allow-listen` 权限（`src-tauri/capabilities/`），否则收不到事件。监听失败时界面会提示。

**类型**
- TypeScript 类型由 `ts-rs` 从 Rust 生成，放在 `apps/desktop/src/bindings/`。`cargo test` 检查它们是否最新；修改后运行 `COLIMAIL_UPDATE_BINDINGS=1 cargo test -p mail-engine --test bindings`。
- 整数生成为 `number`。ID 和时间都远小于 2^53，不会丢精度。
- 错误带稳定的错误码（`ApiError.code`），文案由前端翻译。

**界面结构**（`apps/desktop/src/`）
- `Shell.tsx` 是三栏：`panes/Sidebar`（账户、状态、文件夹树）、`panes/MessageList`、`panes/ReadingPane`。两栏之间的分隔条可以拖动或用方向键调整，宽度和主题、语言一起存在 `localStorage`（`settings.ts`），只存界面偏好，不存邮件内容。
- 文件夹树由 `folders.ts` 按 `FolderView.path` 生成：有角色的文件夹排在最前（顺序见 `ROLE_ORDER`），连同它的子文件夹；其他按名称排序。只含子文件夹、本身打不开的层级如果下面没有东西就不显示。`path` 由 Rust 按服务器的分隔符切分。
- 文件夹的操作在行尾的“…”按钮或右键菜单里（`components/menu.tsx`），键盘上用 Tab 移到按钮，或按菜单键；顶层的新文件夹用账户名旁边的按钮。对话框在 `components/folder-dialogs.tsx`。打开着的文件夹被删掉后，回到该账户的收件箱。
- 邮件列表（`panes/MessageList`）每行固定 68 像素，只渲染看得见的行（`virtual.ts`），只读这些行所在的页（`message-rows.ts`，每页 100 封）。离开视野的页 10 秒后从缓存删掉，所以内存不随滚动增长。总高度超过 800 万像素时按比例缩放滚动条（浏览器元素高度上限约 3300 万像素，50 万封就超了），滚轮仍按行滚动。相邻的页立即读；拖滚动条这种远跳要停 60 ms 才读，否则途经的每个位置都会排队查询。
- 选择按邮件 ID 记（`selection.ts`）：单击、Ctrl 加减、Shift 选一段、Ctrl+A 全选，方向键加 Shift 扩展。同步时上方来了新邮件，选择不变，列表顶端那一行也留在原处；只有滚到最顶时才让新邮件出现在眼前。
- 列表组件不管数据从哪来：`panes/MailboxMessages`（文件夹和统一收件箱）和 `panes/SearchResults` 各自提供行和按位置取 ID 的函数。
- 按会话显示是默认的，用左下角的按钮切换（`settings.ts` 的 `conversations`）。这时列表的选择记的是会话 ID，来了新邮件选择不变。搜索结果总是一行一封。
- 阅读区上方列出会话里的邮件，点击或按 N、P 切换，下方只显示一封。会话里来了新邮件时，正在读的那封不会被换掉。会话列表显示其他文件夹里的封数，所以任何文件夹变化都会刷新它。
- 已读和星标（D-32）：阅读区右上角的按钮和快捷键 U、S 改正在读的那封；选了多行时，U、S 和阅读区里的按钮改全部选中的行，U、S 按当前那一行的相反状态来定。鼠标移到列表的一行上会出现星标，点它不会打开邮件；它对读屏软件隐藏，因为 `option` 里不能放按钮，键盘用 S。界面不自己先改显示，等事件来了再读，构建版里约 0.14 秒。
- 回复、全部回复、转发：日期旁边的按钮和快捷键 R、A、F，针对正在读的那封，会话里也是；选了多行时不起作用。按住不放只开一个窗口。
- 移动、归档、删除：快捷键 E、M、Del 和多选时的按钮针对列表里选中的行，会话行是当前文件夹里的整个会话；邮件标题旁的按钮只针对那一封，会话有多封时上方另有一组针对整个会话。之后自动打开下一行。M 打开选文件夹的窗口（`components/move-dialog.tsx`），可以输入名字筛选；不同账户的邮件不能一起移动。彻底删除的确认框默认停在“取消”。
- 从搜索结果里删除的邮件其实还在“已删除”里，仍能搜到，所以由界面在这次搜索里隐藏（`Shell.tsx` 的 `hidden`）。
- 正文显示满 1 秒后自动标为已读（`ReadingPane.tsx` 的 `READ_DELAY_MS`）。
- 会滚动的容器都要有 `relative`：里面的 `sr-only` 文字是绝对定位，否则不会被裁住，会把整个页面撑得比窗口高。
- 没有成功的改动显示在窗口顶部（`components/failures.tsx`），直到用户重试或关掉。
- 统一收件箱只在有两个以上账户时出现，并且是默认打开的位置。它和搜索所有账户时，每行显示所属账户的地址。
- 搜索框（`components/search-box.tsx`，状态在 `search.ts`）一直在列表上方：停止输入 200 ms 后搜索，输入法组字时不搜；新结果到之前保留旧结果；Esc 或打开任何文件夹结束搜索。结果上方写明没下载过的邮件不搜正文。同步时最多每秒重新搜索一次，行的已读、星标变化则立即刷新。
- 添加和修改账户的弹窗是 `components/add-account.tsx` 和 `account-settings.tsx`，共用 `account-form.tsx` 里的表单，只在打开时渲染，关闭后密码不留在内存状态里。账户设置里的“特殊文件夹”选了立即生效，不用按保存。Gmail 和 Outlook 的步骤里没有任何输入框。
- **写信窗口**（`src/compose/`，D-39）：每封信一个独立窗口，入口是单独的 `compose.html`，主窗口不加载编辑器。主窗口关掉后写信窗口照常工作，有按钮能重新打开主窗口。设置改变时，其他窗口靠 `localStorage` 的 `storage` 事件跟着变。
  - 保存（`saver.ts`）：停止修改 0.5 秒后保存，一直在改则每秒一次；一次只存一份，失败后每 3 秒重试。窗口失去焦点时马上保存。没碰过的信不保存。窗口顶部写明在哪里：正在保存、本机、服务器、失败的原因。
  - 回复和转发的原文在编辑器下面单独一块（`quote.tsx`），可以去掉、恢复或转成可编辑文字；说明由 `quoteIntro` 写。回复时焦点在正文，转发时在收件人。
  - 附件（`attachments.tsx`、`files.ts`）：按钮、Ctrl+Shift+A、拖放、粘贴。一个接一个地添加，显示进度，可以取消；失败的留在列表里说明原因，直到用户关掉。拖动文件时窗口上显示各处会怎样：正文上放图片是内嵌，其他地方都是附件。引用的原文在 iframe 里，会吞掉拖到它上面的文件，所以鼠标没有真正移到上面时，它不接收指针事件。关窗要等文件加完；有没加上的就不关，让用户看到。
  - 大小超过上限时用红字说明；没超过上限但超过 25 MB 时提示对方可能收不了。容易被拒收的类型（`is_often_refused`，照 Gmail 的列表）只提示，不禁止（D-59）。
  - 收到关窗请求时，Rust 先拦下并发 `compose-close` 事件，页面存完再调用 `action_close_composition`；存不了就问用户。页面 3 秒没有反应时，再关一次就直接关掉，已存的内容仍在。结束进程时留下的 `is_open` 由下次启动的 `compose::recover` 清理。
  - 从列表打开草稿要双击、按回车，或点阅读区的“继续写”；单击只预览，免得用方向键翻看时弹出一堆窗口。
  - 自己存的 HTML 原样放回编辑器（保留连续空格）；来自服务器的（`isRaw`）先像粘贴一样清洗。
  - 地址由 `addresses.ts` 解析，认识 `名字 <a@b>`、引号、全角字符和中文标点。逗号、分号、回车或离开输入框时变成地址块；无效的显示为红色，双击或按回车可以改，Backspace 和 Delete 删除。域名可以用中文（发送时要转成 punycode），`@` 前面不行。
  - 发送按钮和 Ctrl+Enter（`Compose.tsx` 的 `send`）：正在输入的地址先变成地址块；主题为空、或提到附件却没有附件时先问，合成一次提问；发送期间整个窗口不能操作。Ctrl+Enter 在捕获阶段处理，否则编辑器会换行。
  - 缺少附件（`mentions.ts`，D-63）：看用户自己写的正文和主题，不看引用；回复的主题也不看，那是对方写的。按分句找中文、英文、德文里表示“我附上了”的说法，同一分句里说的是对方的附件、没有附件等情况时不算。正文里有内嵌图片，说的又是图片时也不算。例子在 `mentions.test.ts`，误报或漏报就往里加。
  - 编辑器是 TipTap，能用的内容都在 `extensions.ts` 里。`injectCSS` 必须是 `false`，样式在 `styles.css`。只有“- ”和“1. ”会自动变成列表，其他 Markdown 写法不转换。
  - 图片在 HTML 里写成 `<img src="cid:<32 位十六进制 ID>">`，这个 ID 以后就是 Content-ID；屏幕上由 node view 换成 `draft:` 地址。单张最多 10 MB，合计只受整封邮件的上限限制。宽于 640 像素的按 640 显示，原图不变。从正文里删掉的图片要留到关窗，因为可以撤销。
  - 组字期间不能改文档：按钮的操作和插入图片都经过 `afterComposition`。地址栏在组字结束后才看有没有分隔符。
- **发件箱**（`components/outbox.tsx`）在主窗口顶部，只在有内容时出现。顺利的邮件几秒内就发完，所以等待和正在发送的超过 3 秒才显示。“再发一次”要点两下，先说明可能重复。
- **设置**（`components/settings-dialog.tsx`）：左下角的按钮或 Ctrl+, 打开，分成外观、通知、后台运行、更新、主密码、日志六块，改了立即生效。以后的设置加一个 `Section`。Rust 要用的设置存在数据库（引擎的 `preferences.rs`，新加的字段要有默认值），开机启动只问系统，外观仍在 `localStorage`。
- 快捷键在 `shortcuts.ts` 的一张表里，帮助窗口也从这张表生成。输入框里只响应 F6；输入法组字时和弹窗打开时都不响应。
- 主题是 `<html>` 上的 `dark` 类，在第一次渲染前设置，避免深色时先闪白。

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
  4. 任何原因结束时（包括注销 Windows）都在 `RunEvent::Exit` 里停掉引擎、关闭数据库，最多 10 秒。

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

开发和测试期间绝不能碰 v1 用户数据，正式版也不读写它（D-64、D-83）。桌面版默认用系统应用数据目录下以应用标识命名的目录，可以用 `COLIMAIL_DATA_DIR` 换成别的目录（例如 `mail-cli` 用的那个）；连测试服务器时用 `COLIMAIL_TRUST` 指定要额外信任的证书。桌面版还可以用启动参数 `--data-dir`。数据目录由调用方传给引擎，引擎内部不写死路径。`mail-cli` 必须用 `--data-dir` 或环境变量 `COLIMAIL_DATA_DIR` 指定目录，没有默认值，而且总是用开发版的钥匙串；开发时用仓库里已忽略的 `.dev-data/`。

| | v1 | v2 开发版 | v2 正式版 |
|---|---|---|---|
| 应用标识 | `com.jiong.colimail` | `com.jiong.colimail.v2dev` | `com.colimail.desktop` |
| 产品名 / 程序 | `Colimail` / `colimail` | `Colimail v2 Dev` / `colimail-desktop` | `Colimail` / `colimail` |
| 数据目录 | `ProjectDirs("com", "Colimail", "Colimail")` | 以标识命名的目录 | 以标识命名的目录 |
| 日志目录 | `ProjectDirs("", "", "Colimail")` | 数据目录下的 `logs/` | 同左 |
| WebView 的数据 | 本地应用数据目录下以标识命名的目录 | 同左，标识不同 | 同左，标识不同 |
| 钥匙串服务名 | `com.colimail.app`、`.auth`、`.wallet` | `com.colimail.v2dev` | `com.colimail.desktop` |
| 深链接协议 | `colimail://` | 不注册，否则会抢走 v1 的注册 | 不注册 |
| 自动更新 | 启用 | 不启用 | 启用（第 12 节） |
| 开发服务器端口 | 1420 | 1430 | 无 |
| 通知的 AppUserModelID | 应用标识 | 应用标识，启动时写入注册表 | 同左，快捷方式也带上 |
| 开机启动项 | 无 | `Colimail v2 Dev`，默认没有 | `Colimail`，默认没有 |
| 安装目录和注册表 | `Software\jiong\Colimail`、卸载项 `Colimail` | 不安装 | 和 v1 相同，这样才能替换它 |

- 钥匙串条目名以数据目录的随机 ID（`profile-id` 文件）开头，多个数据目录互不覆盖。
- 两个版本的标识和钥匙串服务名在引擎的 `edition.rs`，程序按标识判断自己是哪一个（D-84）。
- v1 在 Windows 上还会在 `HKCU\Software\Classes\colimail` 登记深链接，指向 `colimail.exe`。更新到 v2 后它仍在，点这种链接只会打开主窗口。

**把开发版的数据交给正式版**（D-85，引擎的 `transfer.rs`）：`mail-cli copy-to-release <正式版的数据目录>`。先占住源目录的锁，把文件复制到旁边的 `<目录>.unfinished`，再复制钥匙串条目，最后改名，所以中途结束不会留下看似完整的副本。源数据只读，正在使用时拒绝；目标已有内容时也拒绝。日志、附件的临时副本和锁文件不复制。有主密码时在终端里问。

用户的数据在发布时这样切换。要在用户自己的终端里做，不能在 Claude 桌面应用里，否则写进 `%APPDATA%` 的内容只有那个应用看得见：
1. 在开发版的设置里关掉“开机时启动”，然后从托盘退出，确认没有 `colimail-desktop` 和 `mail-cli` 进程。
2. 正式版还没启动过。启动过的话，先退出，把 `%APPDATA%\com.colimail.desktop` 改名留着。
3. `cargo run --release -p mail-cli -- --data-dir .dev-data/real copy-to-release "$env:APPDATA\com.colimail.desktop"`（PowerShell，在仓库根目录）。
4. 打开正式版，确认三个账户都在、状态是“已是最新”、草稿和发件箱没有少，需要的话重新打开“开机时启动”。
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
| 选出下一封要预下载的邮件，10 万封已下载（P2-10，2026-12-22 重跑，其他各项没有变慢） | 5 ms | |

数据库约 1 GB。测的是文件已在系统缓存里的情况，没测刚开机、机械硬盘和低配电脑。

P2-3 改成按位置分页后，保存变慢的原因已拆开测过：每页都 `count(*)` 一次（50 万封约 20 ms）时，同步时保存的 p95 是 722 ms；去掉计数后是 133 ms，剩下的来自远处 OFFSET 的读和写争用。所以总数改由触发器存在 `folders.message_count`（迁移 0008），读它只要 14 µs，代价是每存一封多一次更新，合计 176 ms。保存在后台，界面不等它。

2026-12-23（P4-5 之后）重跑，各项没有变慢：列表最慢 39 ms，搜索合计 110 ms，同时有读时保存 500 封 222 ms。

2026-12-23（P5-7）再跑，和阶段 4 的代码（`be18ba8`）各用自己的数据、交替各测两次，没有变慢。当时电脑上开着游戏（CPU 占用约 10%），所以两边都有起伏，只跑一次会误以为慢了两成：

| p95 | 阶段 4 | 阶段 5 |
|---|---|---|
| 列表最慢的一项（两个文件夹合并的最后一页） | 41 / 49 ms | 50 / 43 ms |
| 搜索合计 | 116 / 87 ms | 87 / 85 ms |
| 同时有读时保存 500 封 | 236 / 132 ms | 128 / 90 ms |

**启动和内存**（P5-7，2026-12-23；同一台电脑，正式构建配置编译的开发版，三个真实账户约 8800 封，数据在机械硬盘上，程序不是开机后第一次启动，窗口在隐藏桌面上，连续启动 5 次）：从创建进程到第一次画出内容和邮件列表，中位数 0.47 秒，最慢 0.59 秒。窗口打开 20 秒后共 7 个进程，私有内存 282 MB（工作集 447 MB）；关窗 20 秒后只剩 1 个进程，19 MB（工作集 59 MB）。没测刚开机后的第一次启动。

**语句缓存**（`store.rs` 的 `STATEMENTS`）：每个连接留 256 条编译好的语句，要比 `mail-store` 里用 `prepare_cached` 的地方多。`rusqlite` 默认只留 16 条，P4-2 和 P4-4 给保存邮件加了几条查询后放不下，每封邮件都要重新编译全部语句，保存 500 封从 65 ms 变成 232 ms（debug 构建），改大后是 85 ms。

**界面的大邮箱实测**（P2-3）：`mail-cli fill <账户 ID> --count 500000` 往一个本地文件夹里写假邮件，约 1 分钟。账户的服务器要连不上（例如端口 9），否则同步会删掉服务器上没有的文件夹。然后用这个数据目录启动构建版，经 DevTools 协议滚动和计时（STATUS.md 交接里有方法）。2026-12-20 在 Windows 的 debug 构建（SQLite 未优化）上，测的时候总数还是每页现数（迁移 0008 之前），所以跳转的时间偏高：

| 操作 | 结果 |
|---|---|
| 滚轮连续滚 300 下 | 帧时间 p95 6.4 ms，最长 37.5 ms，没有超过 50 ms 的帧 |
| 随机跳到任意位置，到真实的行出现 | p95 146 ms（含 60 ms 停顿判断） |
| 2000 次快速远跳（模拟拖滚动条）之后 | 停下 119 ms 后显示，JS 堆 3.3 MB，与刚打开时的 2.5 MB 相近 |
| Ctrl+A 选中 50 万封 | 374 ms，JS 堆 8.3 MB |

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
| 电脑上的其他用户看不到数据目录 | `data_dir.rs` 的 `others_cannot_look_into_the_directory`（Unix；Windows 靠上级目录的权限） |

依赖的漏洞用 `cargo audit`（仓库根目录）和 `npm audit`（`apps/desktop/`）查。发布前要重查，因为新的公告随时会有。

**桌面冒烟测试**（发布前用正式构建的开发版走一遍，连 Dovecot 和本地发信服务器）：添加账户 → 同步 → 打开邮件 → 搜索 → 写信发送，“已发送”里恰好一封 → 关窗后只剩托盘，来新邮件仍能收到 → 设主密码 → 退出后锁定 → 输错、输对密码 → 退出后没有 `-wal` 和残留进程；全程没有 CSP 报错。

**真实账户规则：** 默认测试不连接真实账户。需要时由用户明确同意；写操作只在专用文件夹 `Colimail-Test` 内进行，只给用户指定的地址发信。凭据由用户自己输入或配置，不出现在对话、日志和提交里。

**在构建版里测试（Windows）**
- 用 `npm run tauri build -- --debug` 构建，加 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9333 --disable-features=CalculateNativeWinOcclusion"` 启动（不关遮挡检测时截图会卡住），用 DevTools 协议检查页面和调用命令。连着跑几次时，给每次设不同的 `WEBVIEW2_USER_DATA_FOLDER` 和端口。主窗口的标题是 `Colimail v2 Dev`，语言存在 WebView 的数据目录里，换目录会变回系统语言。主窗口的地址是 `http://tauri.localhost/`，写信窗口是 `…/compose.html`，按前缀找会认错。
- 用户可能正在用电脑：用 `CreateDesktop` 建一个隐藏桌面，在 `STARTUPINFO.lpDesktop` 里指定它来启动程序（先让另一个进程一直留在那个桌面上，否则偶尔会一启动就退出），窗口就不会出现在屏幕上、也不抢焦点，DevTools 照常能用。那里没有任务栏，托盘图标点不了，菜单项可以给 `tray_icon_app` 窗口发 `WM_COMMAND`（没换过语言时，打开、退出、写信是 1000 到 1002，每换一次加 3；锁定时打开、退出是 1000 和 1001，解锁后打开是 1002）；菜单弹不出来，但枚举 `HMENU` 可以读到它的文字。
- Claude 桌面应用里启动的程序写 `HKCU` 只写进私有副本，通知和启动项要从终端面板启动程序来测。横幅可以用 UI Automation 点（`FlexibleToastView`），要等它停稳约 1.5 秒；全屏游戏时不弹。
- Dovecot 偶尔会漏报 IDLE：邮件恰好在它让连接休眠的那一刻到达时，要到下一封才通知。
- 断网用一个 TCP 代理转发到 Dovecot 来模拟，账户用 `mail-cli account add` 添加，要设 `COLIMAIL_TRUST`。Dovecot 容器不提供 SMTP；P4-4 和 P4-5 用一个临时的 Node 脚本收信并投进 Dovecot 的收件箱，证书用 `tests/dovecot/certs/server.pem`。
- 让窗口渲染出错：伪造 `query_accounts` 返回 `[null]`，写信窗口里再用 `action_rename_account` 触发刷新。
- 伪造命令的返回值用 `Fetch.enable` 拦截 `http://ipc.localhost/<命令名>`，只拦 POST，OPTIONS 要放行。关窗要给窗口发 `WM_CLOSE` 才会走页面的保存流程；页面自己调用命令关窗后，那个页面的 DevTools 请求不会再有回应，不要等。
- 拖文件用 `Input.dispatchDragEvent`，`data.files` 填真实路径，文件夹也行。系统的选文件窗口是属于本程序的 `#32770` 窗口：给里面 ID 为 1148 的输入框（另存时是 1001）发 `WM_SETTEXT`，再发 `WM_COMMAND` 1 确定。`cargo test` 可能把 `target/debug/colimail-desktop` 换成开发版，之后要重新构建。
- 查外连用 `--host-resolver-rules` 把域名指到自己的端口，加 `--log-net-log=<文件>` 查 DNS。`Log.enable` 会补发之前的日志，查 CSP 报错要先重新加载页面。鼠标事件的坐标是 CSS 像素（本机缩放 1.5）。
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

**自动更新**（`updates.rs`，D-87、D-88）
- 只有正式版启用。数据打开 30 秒后第一次检查，之后每 24 小时一次，失败时 1 小时后再试，不打扰用户。设置里可以关掉或手动检查。只访问 GitHub，不带任何标识。
- 状态是引擎的 `UpdateState`，变化时发 `update` 事件，页面用 `query_update` 读。主窗口顶部的提示条、设置里的一块和打不开数据的界面共用 `components/updates.tsx`。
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

前提，缺一项都先不要打标签：
1. STATUS.md“需要用户处理”里标着“发布前”的几项都有了结论：代码签名证书、`OAUTH_CREDENTIALS_JSON` 是否和本机一致、真实 Windows 上的更新实测、怎样对待 v1 用户。
2. 已推送 `v2`，CI 的三个系统和 Dovecot 任务都通过（macOS 从阶段 5 起还没有编译过）。
3. 重跑 `cargo audit` 和 `npm audit`，走一遍第 11 节的“桌面冒烟测试”。

步骤：
1. 在 GitHub 上从 `v2` 手动运行一次 `release.yml`（只构建），下载附件：在真实的 Windows 上从 v1.0.2 更新和全新安装各走一遍，在 Mac 和 Linux 上至少能安装、打开、登录、收信、退出。
2. 把 CHANGELOG 里 2.0.0 的“Unreleased”改成当天的日期，核对它和 `RELEASE_NOTES.md`；删掉 README 里“还没有发布”的那段并改写版本说明。提交。
3. 决定合并方式：标签可以直接打在 `v2` 上，因为触发的是标签所在提交里的流程；`main` 上现在还是 v1，要不要把 `v2` 合并过去由用户决定。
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
- **读信**：真实邮件的显示效果没有逐封看过；系统代理下加载远程图片、macOS 的 `quarantine` 标记没测。焦点在邮件正文里时快捷键和 F6 不起作用（D-13 的代价），只能用 Tab 或鼠标。
- **账户**：内置表里各家的服务器地址没有连过；浏览器重新登录只用模拟服务器测过；没有用关掉 IMAP 的真实 Outlook 账户走过提醒；邮件地址和登录名不同的 Microsoft 账户没测；系统钥匙串在 macOS 上没测。
- **邮件操作**：服务器接受 STORE 却不保存某个标记时，本地会一直显示已改；没有 COPYUID 而且副本过一会儿才出现时，邮件会短暂消失。Gmail 里加星标后，最多 10 分钟才出现在“已加星标”里。选中的邮件被别的程序删掉后仍留在选择里。真实收件箱里的归档没测。
- **文件夹**：两个文件夹互换名字时认不出来；没认出改名时，从旧文件夹移出或删除它的改动会消失，没有提示；新建文件夹的回答丢失、又马上被别人改名时，会多出一个空文件夹。Outlook 和 GMX 上连着时改名、几十万封的文件夹、别的分隔符没测。
- **P4-1**：从真正的 Word 里复制（用的是照 Word 格式写的 HTML）。
- **P4-2**：Thunderbird 等真实程序写的草稿（用的是自己拼的邮件）；真实账户断网时写草稿、换账户、没有草稿文件夹；没有 MOVE 的服务器上，替换别的程序写的草稿时 COPY 的回答恰好丢失，“已删除”里会多一份原件。关机时系统直接结束程序，最多丢最后一秒，没有实际关机试过。
- **P4-3**：引用在 Gmail 网页版、Outlook、Apple Mail 等程序里的实际样子（只在自己的阅读区看过生成的邮件）；真实新闻邮件的引用；几 MB 的 HTML 原文；PGP 和 S/MIME 邮件的转发（签名会成为附件）。没有写尺寸的跟踪像素认不出来，会留在引用里。整页都用绝对定位排版的原文，引用里可能被裁掉。
- **P4-4**：发出的邮件在 Gmail 网页版、Outlook、Apple Mail 里的样子（只在自己的阅读区看过）；别的服务商会不会自己保存副本、要多久（超过 10 秒会出现两份）；真实服务器的限额和 greylisting、真实的发信登录被拒（用假服务器测过）；几十 MB 的邮件在慢网络上发送；关机时正在发送；macOS 上的 Cmd+Q。
- **P4-5**：用鼠标从资源管理器真正拖文件、从剪贴板真正粘贴文件（拖放用 DevTools 传真实的文件，粘贴用页面事件模拟）；在写信窗口里点开附件（只试过另存）；macOS 和 Linux 上的拖放、粘贴和选文件窗口；接近上限的邮件和真实服务器的 552、程序附件被拒；慢网络上关窗后传大草稿，期间这个账户的同步要等它（25 MB 在 1 Mbit/s 上约 5 分钟，D-62）。没用过的“其他”服务商，第一次发送时才知道大小上限。
