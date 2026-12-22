//! What a folder is for, if the server does not say so (RFC 6154). Only the name is left then.

use mail_proto::imap::{Folder, FolderRole, decode_folder_name};

/// In lower case. Names that mean different things in different programs are left out.
const NAMES: [(FolderRole, &[&str]); 5] = [
    (
        FolderRole::Trash,
        &[
            "trash",
            "deleted",
            "deleted items",
            "deleted messages",
            "bin",
            "papierkorb",
            "gelöscht",
            "gelöschte elemente",
            "corbeille",
            "papelera",
            "cestino",
            "已删除",
            "已删除邮件",
            "刪除的郵件",
            "ゴミ箱",
        ],
    ),
    (
        FolderRole::Archive,
        &["archive", "archives", "archiv", "归档", "存档", "封存"],
    ),
    (
        FolderRole::Junk,
        &[
            "junk",
            "junk email",
            "junk e-mail",
            "spam",
            "bulk mail",
            "spamverdacht",
            "垃圾邮件",
            "垃圾郵件",
            "迷惑メール",
        ],
    ),
    (
        FolderRole::Sent,
        &[
            "sent",
            "sent items",
            "sent mail",
            "sent messages",
            "gesendet",
            "gesendete elemente",
            "已发送",
            "已发送邮件",
            "寄件備份",
        ],
    ),
    (
        FolderRole::Drafts,
        &["draft", "drafts", "entwürfe", "草稿", "草稿箱"],
    ),
];

/// Gives folders with well-known names their role, for every role that the server has not assigned
/// itself. Only at the top level or directly in the inbox, where such folders are.
pub(crate) fn assign(folders: &mut [Folder]) {
    for (role, names) in NAMES {
        if folders.iter().any(|folder| folder.role == Some(role)) {
            continue;
        }
        // The order of the names decides if there are several.
        let find = |name: &&str| {
            folders.iter().position(|folder| {
                folder.role.is_none() && folder.selectable && top_level_name(folder) == **name
            })
        };
        if let Some(index) = names.iter().find_map(find) {
            folders[index].role = Some(role);
        }
    }
}

/// Returns an empty name for folders that are further down.
fn top_level_name(folder: &Folder) -> String {
    let name = decode_folder_name(&folder.name).to_lowercase();
    let Some(delimiter) = folder.delimiter.as_deref().filter(|d| !d.is_empty()) else {
        return name;
    };
    let inbox = format!("inbox{delimiter}");
    let name = name.strip_prefix(&inbox).unwrap_or(&name);
    if name.contains(delimiter) {
        String::new()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, role: Option<FolderRole>) -> Folder {
        Folder {
            name: name.to_owned(),
            delimiter: Some("/".to_owned()),
            role,
            selectable: true,
        }
    }

    #[test]
    fn names_only_count_where_the_server_says_nothing() {
        let mut folders = [
            folder("INBOX", Some(FolderRole::Inbox)),
            folder("Gone", Some(FolderRole::Trash)),
            folder("Trash", None),
            folder("INBOX/SPAM", None),
            folder("Work/Archive", None),
            folder("Sent Items", None),
            folder("Sent", None),
            // 草稿
            folder("&g0l6Pw-", None),
        ];
        assign(&mut folders);
        let roles = folders.map(|folder| folder.role);
        assert_eq!(
            roles,
            [
                Some(FolderRole::Inbox),
                Some(FolderRole::Trash),
                None,
                Some(FolderRole::Junk),
                None,
                None,
                Some(FolderRole::Sent),
                Some(FolderRole::Drafts),
            ]
        );
    }
}
