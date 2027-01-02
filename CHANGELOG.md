# Changelog

What changes for users in each version. Installers are on the
[releases page](https://github.com/daodreamer/colimail/releases).

## [Unreleased]

### Added

- Optional Colimail account: sign in with Google or an email code. All features work without it
- Schedule send. Computer must be on with Colimail running
- Templates for text that is used often: insert while writing, save a selection, manage in settings. Without images
- Move folders into other folders or to the top level: drag in the folder list, or “Move to…” in the menu. With undo
- Access explained before Google and Microsoft sign-in, with a link to the privacy policy

### Changed

- Settings and keyboard shortcuts: in one menu at the bottom of the folder list

### Fixed

- Messages occasionally stuck at “Sending”
- Scheduled message rarely failing if the network changed just as it was being sent
- macOS: no question about unsent or scheduled messages when quitting with ⌘Q, the menu or the Dock
- macOS: right-clicking a folder selected its name
- Keyboard focus lost after moving a folder with “Move to…”

## [2.1.0] - 2026-12-31

### Added

- Promotions for marketing mail. Bills, shipping notices and attachments stay in inbox. Can be turned off
- Marketing often deleted unread goes to Promotions. Sorted on device
- One-button unsubscribe
- Drag messages to folders
- Search highlighting (macOS and Linux message text: plain text only)
- About Colimail section and `colimail --version`

### Changed

- License: MIT to Apache 2.0

### Fixed

- Some new mail arriving an hour late
- Gmail: undo failing after bulk actions
- Restored messages lingering after deletion on another device
- macOS: ⌃⌘F opening search instead of full screen

## [2.0.3] - 2026-12-28

### Added

- Save all attachments of a message at once, without replacing existing files
- Empty the trash and the junk folder from their menu

### Changed

- If the disk is full while an attachment is saved, the message says so

### Fixed

- Gmail: messages that were moved to the trash offline and then deleted forever no longer stay in All Mail
- macOS: the settings no longer jump when they open
- macOS: the window buttons stay in place after the window was shared

## [2.0.2] - 2026-12-27

The files were replaced later on the same day. If you installed 2.0.2 before that, install it again by hand.

### Added

- Four sounds for new mail on Windows and macOS
- The number of unread messages on the Windows taskbar and tray icons, and in the tray tooltip on all systems
- Mark everything in a folder or in all inboxes as read
- macOS: the logo and the name beside the window buttons

### Fixed

- Messages that were just deleted or moved are not opened or marked as read again on a busy computer
- Messages that were deleted or moved on another device do not stay chosen
- Marking many messages in a large folder is faster and does not delay new mail
- Windows: links copied out of a message work in other programs
- Windows: keyboard shortcuts work while the focus is in a message
- macOS: notifications for new mail appear, and a click on them opens the message
- macOS: the window buttons are centred and stay in place while you write
- macOS: no frame around the sidebar after the settings were closed with the mouse

## [2.0.1] - 2026-12-26

### Added

- A context menu and a delete button for messages in the list
- Folders and searches reopen where you left them
- Search results show the folder of each message

### Changed

- A new icon
- Windows: a context menu in the style of Colimail, without browser commands
- Windows: a new setup program in English and Chinese that updates in place

### Fixed

- Links that are copied from a message into another one or into a signature work for the recipients
- Windows: copying a link gives its real address
- A double click on the star of a draft no longer opens it

## [2.0.0] - 2026-12-25

A complete rewrite. The interface only reads mail that is on your computer, so it never waits for a server
and works offline.

### Before you update from version 1

- **Add your accounts again.** Mail on the servers is not touched.
- **Local drafts, settings and the wallet are not taken over.** Finish or send your drafts first.
- **Version 2 deletes the data of version 1** after its first successful start. If there are unsent drafts, it
  asks whether to keep them, as the SQLite database `colimail-1-drafts.db`.
- Version 1.0.2 installs the update as soon as it has found it, whatever you answer.
- On macOS and Linux, version 1 may report a failed update that has worked. Restart it. On Linux, it can only
  update an AppImage, so install a new `.deb` or `.rpm` by hand.

### Added

- One inbox for all accounts, and conversations
- Offline changes, an outbox, and drafts that survive a crash and are kept on the server
- Undo for archiving, moving, deleting and marking as junk
- Full-text search in all downloaded mail, in any language
- Writing with fonts, colours, tables, pictures, signatures, address completion and quoted originals
- Remote pictures, except in junk and suspicious mail, without recognizable trackers
- Printing, `mailto:` links, keyboard shortcuts (press `?`), tray, notifications and start with the computer
- English and Chinese, light and dark

### Changed

- A new interface that stays fast with 500,000 messages
- Gmail and Outlook accounts only log in with the browser, not with app passwords
- Updates are only installed when you choose to

### Security

- The database and all messages are always encrypted, optionally with a master password
- Messages cannot run scripts, and links show where they go before they are opened
- Logs contain no addresses, subjects, folder names or content
- Opened attachments are deleted when Colimail quits, and the browser component keeps no message content
- Pictures are only loaded through the system proxy if there is one
- Updates must be signed for exactly their version

### Removed

- Wallet signatures (CMVH), ENS names and the login to a Colimail account
- `colimail://` links, and the presets for QQ Mail and 163 Mail

## Version 1 and earlier

| Version | Date | Changes |
| --- | --- | --- |
| 1.0.2 | 2026-12-19 | Security: email HTML is isolated, and the master password really protects cached mail. Delete old copies of `colimail.db`, because their encryption key can be read |
| 1.0.1 | 2026-03-25 | Google accounts stay signed in |
| 1.0.0 | 2025-11-25 | Wallet signatures for messages (CMVH) and ENS names |
| 0.6.3 | 2025-11-14 | Export of the logs |
| 0.6.2 | 2025-11-08 | Encryption of cached mail with a master password |
| 0.6.1 | 2025-11-08 | Automatic updates |
| 0.6.0 | 2025-11-03 | Fixes for the Google login |
| 0.5.0 | 2025-11-01 | Colimail accounts |
| 0.4.4 | 2025-10-31 | System tray, system notifications, sender names and log files |
| 0.4.3 | 2025-10-30 | Creating and deleting folders, and context menus |
| 0.4.2 | 2025-10-29 | Local drafts |
| 0.4.1 | 2025-10-29 | Starred messages, and fixes for port 465 and international folder names |
| 0.4.0 | 2025-10-27 | Presets for providers, a connection test, and more than 500 messages at GMX |
| 0.3.0 | 2025-10-26 | Passwords and tokens are stored in the system keyring |
| 0.2.x | 2025-10-26 | A new interface with search, pagination and an unread filter |
| 0.1.x | 2025-10-24 | First beta versions |
