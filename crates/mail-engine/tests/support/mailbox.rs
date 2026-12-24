//! Folders with messages for the fake IMAP server.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::RangeInclusive,
    sync::{Arc, Mutex, MutexGuard},
};

use mail_test_server::{FakeServer, Step, current_connection};

#[derive(Clone)]
pub struct Mail {
    pub headers: String,
    pub body: String,
    pub flags: String,
    pub date: &'static str,
    pub structure: &'static str,
    pub gmail_id: Option<u64>,
}

impl Mail {
    pub fn new(number: u32) -> Self {
        Self {
            headers: format!(
                "Subject: Message {number}\r\nMessage-ID: <{number}@example.com>\r\n\r\n"
            ),
            body: format!("Text {number}\r\n"),
            flags: String::new(),
            date: "01-Jan-2024 00:00:00 +0000",
            structure: r#"("TEXT" "PLAIN" NIL NIL NIL "7BIT" 1 1)"#,
            gmail_id: None,
        }
    }
}

pub struct FakeFolder {
    pub attributes: &'static str,
    pub uid_validity: u32,
    pub uid_next: Option<u32>,
    pub mails: BTreeMap<u32, Mail>,
    /// Only reported if the server has CONDSTORE.
    pub highest_modseq: Option<u64>,
    /// The messages whose flags changed, with the state that this led to.
    pub changes: BTreeMap<u32, u64>,
    /// Whether messages can have flags that the server does not know.
    pub has_keywords: bool,
}

impl FakeFolder {
    pub fn new(uids: impl IntoIterator<Item = u32>) -> Self {
        let mails: BTreeMap<_, _> = uids.into_iter().map(|uid| (uid, Mail::new(uid))).collect();
        Self {
            attributes: "",
            uid_validity: 1,
            uid_next: Some(mails.keys().last().map_or(1, |uid| uid + 1)),
            mails,
            highest_modseq: Some(1),
            changes: BTreeMap::new(),
            has_keywords: true,
        }
    }

    /// Changes the flags like another mail program would.
    pub fn set_flags(&mut self, uid: u32, flags: &str) {
        flags.clone_into(&mut self.mails.get_mut(&uid).unwrap().flags);
        if let Some(modseq) = &mut self.highest_modseq {
            *modseq += 1;
            self.changes.insert(uid, *modseq);
        }
    }

    pub fn add(&mut self, mail: Mail) {
        let uid = self.uid_next.unwrap();
        self.mails.insert(uid, mail);
        self.uid_next = Some(uid + 1);
    }
}

#[derive(Clone)]
pub struct Folders {
    folders: Arc<Mutex<BTreeMap<String, FakeFolder>>>,
    /// By connection, as on real servers: the engine uses several at the same time.
    selected: Arc<Mutex<HashMap<usize, String>>>,
    /// How many searches and fetches are still answered before the connection breaks once.
    pub fuse: Arc<Mutex<Option<usize>>>,
    pub subscribed: Arc<Mutex<BTreeSet<String>>>,
    /// How many messages were in folders when they were deleted.
    pub lost: Arc<Mutex<usize>>,
}

impl Folders {
    /// The folder that the current connection has selected.
    fn selected(&self) -> String {
        let selected = self.selected.lock().unwrap();
        selected
            .get(&current_connection())
            .cloned()
            .unwrap_or_default()
    }

    /// Makes `server` answer with these folders.
    pub fn serve<const N: usize>(server: &FakeServer, folders: [(&str, FakeFolder); N]) -> Self {
        let folders = folders.map(|(name, folder)| (name.to_owned(), folder));
        let this = Self {
            folders: Arc::new(Mutex::new(BTreeMap::from(folders))),
            selected: Arc::default(),
            fuse: Arc::default(),
            subscribed: Arc::default(),
            lost: Arc::default(),
        };

        let folders = this.clone();
        server.always_with("LIST", move |_| {
            let folders = folders.all();
            let line = |(name, folder): (&String, &FakeFolder)| {
                Step::line(format!(r#"* LIST ({}) "/" "{name}""#, folder.attributes))
            };
            folders
                .iter()
                .map(line)
                .chain([Step::finish("OK done")])
                .collect()
        });

        let folders = this.clone();
        server.always_with("SELECT", move |command| {
            let name = command.split('"').nth(1).unwrap();
            let all = folders.all();
            let Some(folder) = all.get(name) else {
                return vec![Step::finish("NO [NONEXISTENT] no such folder")];
            };
            let mut selected = folders.selected.lock().unwrap();
            selected.insert(current_connection(), name.to_owned());
            let mut steps = vec![
                Step::line(format!("* {} EXISTS", folder.mails.len())),
                Step::line(format!("* OK [UIDVALIDITY {}] x", folder.uid_validity)),
            ];
            let keywords = if folder.has_keywords { r" \*" } else { "" };
            steps.push(Step::line(format!(
                r"* OK [PERMANENTFLAGS (\Answered \Flagged \Deleted \Seen \Draft{keywords})] x"
            )));
            if let Some(next) = folder.uid_next {
                steps.push(Step::line(format!("* OK [UIDNEXT {next}] x")));
            }
            if let Some(modseq) = folder.highest_modseq {
                steps.push(Step::line(format!("* OK [HIGHESTMODSEQ {modseq}] x")));
            }
            steps.push(Step::finish("OK done"));
            steps
        });

        let folders = this.clone();
        server.always_with("UID SEARCH", move |command| {
            if folders.burns() {
                return vec![Step::Disconnect];
            }
            let all = folders.all();
            let mails = &all[&folders.selected()].mails;
            let set = command.strip_prefix("UID SEARCH UID ").map(parse_set);
            let is_wanted = |uid: u32, mail: &Mail| match &set {
                Some(set) => contains(set, uid),
                None => mail.flags.contains(r"\Deleted"),
            };
            let uids = mails.iter().filter(|(uid, mail)| is_wanted(**uid, mail));
            let uids: String = uids.map(|(uid, _)| format!(" {uid}")).collect();
            vec![
                Step::line(format!("* SEARCH{uids}")),
                Step::finish("OK done"),
            ]
        });

        let folders = this.clone();
        server.always_with("UID FETCH", move |command| folders.fetch(command));

        let folders = this.clone();
        server.always_with("UID STORE", move |command| folders.store(command));

        for command in ["UID MOVE", "UID COPY"] {
            let folders = this.clone();
            server.always_with(command, move |command| folders.relocate(command));
        }
        for command in ["CREATE", "RENAME", "DELETE", "SUBSCRIBE", "UNSUBSCRIBE"] {
            let folders = this.clone();
            server.always_with(command, move |command| folders.organize(command));
        }
        for command in ["UID EXPUNGE", "EXPUNGE"] {
            let folders = this.clone();
            server.always_with(command, move |command| folders.expunge(command));
        }
        let folders = this.clone();
        server.always_with("APPEND", move |command| folders.append(command));
        this
    }

    /// Carries out a command like `APPEND "Drafts" (\Draft) "<date>" {5}` with its message.
    pub fn append(&self, command: &str) -> Vec<Step> {
        let (command, message) = command.split_once("\r\n").unwrap();
        let words: Vec<_> = command.split('"').collect();
        let (headers, body) = message.split_once("\r\n\r\n").unwrap();
        let mut folders = self.all();
        let Some(folder) = folders.get_mut(words[1]) else {
            return vec![Step::finish("NO [TRYCREATE] no such folder")];
        };
        let gmail_id = folder.mails.values().filter_map(|mail| mail.gmail_id).max();
        folder.add(Mail {
            headers: format!("{headers}\r\n\r\n"),
            body: body.to_owned(),
            flags: words[2].trim_matches([' ', '(', ')']).to_owned(),
            // Tests are short, so this is never too much.
            date: words[3].to_owned().leak(),
            gmail_id: gmail_id.map(|id| id + 1000),
            ..Mail::new(0)
        });
        vec![Step::finish("OK done")]
    }

    pub fn all(&self) -> MutexGuard<'_, BTreeMap<String, FakeFolder>> {
        self.folders.lock().unwrap()
    }

    /// Answers a `UID FETCH` command.
    pub fn fetch(&self, command: &str) -> Vec<Step> {
        if self.burns() {
            return vec![Step::Disconnect];
        }
        let set = parse_set(command.split(' ').nth(2).unwrap());
        let folders = self.all();
        let folder = &folders[&self.selected()];
        let since = command.split_once("CHANGEDSINCE ").map(|(_, since)| {
            let since: u64 = since.trim_end_matches(')').parse().unwrap();
            since
        });
        let is_wanted = |uid: &u32| {
            let change = folder.changes.get(uid).copied().unwrap_or(1);
            contains(&set, *uid) && since.is_none_or(|since| change > since)
        };
        let wanted = folder.mails.iter().filter(|(uid, _)| is_wanted(uid));
        let lines = wanted.map(|(uid, mail)| Step::line(describe(*uid, mail, command)));
        lines.chain([Step::finish("OK done")]).collect()
    }

    /// Carries out a command like `UID STORE 1:3 +FLAGS.SILENT (\Seen)`. Gmail does it in all
    /// folders.
    pub fn store(&self, command: &str) -> Vec<Step> {
        let words: Vec<_> = command.split(' ').collect();
        let [_, _, set, action, flag] = words[..] else {
            panic!("{command}");
        };
        let set = parse_set(set);
        let flag = flag.trim_matches(['(', ')']);
        let selected = self.selected();
        let mut folders = self.all();
        let mails = &folders[&selected].mails;
        let changed: Vec<_> = mails
            .iter()
            .filter(|(uid, _)| contains(&set, **uid))
            .collect();
        let gmail_ids: Vec<_> = changed
            .iter()
            .filter_map(|(_, mail)| mail.gmail_id)
            .collect();
        let uids: Vec<_> = changed.into_iter().map(|(uid, _)| *uid).collect();
        for (name, folder) in folders.iter_mut() {
            let is_changed = |uid: u32, mail: &Mail| {
                (*name == selected && uids.contains(&uid))
                    || mail.gmail_id.is_some_and(|id| gmail_ids.contains(&id))
            };
            let mails = folder.mails.iter();
            let mut new = Vec::new();
            for (uid, mail) in mails.filter(|(uid, mail)| is_changed(**uid, mail)) {
                let mut flags: Vec<_> = mail.flags.split_whitespace().collect();
                flags.retain(|old| *old != flag);
                if action.starts_with('+') {
                    flags.push(flag);
                }
                new.push((*uid, flags.join(" ")));
            }
            for (uid, flags) in new {
                folder.set_flags(uid, &flags);
            }
        }
        vec![Step::finish("OK done")]
    }

    /// Carries out a command like `UID MOVE 1:3 "Work"`, and tells the new UIDs. Messages with an ID of
    /// Gmail are there only once: moving them to the trash takes them out of all other folders, and
    /// moving them out of there also puts them into `All`.
    pub fn relocate(&self, command: &str) -> Vec<Step> {
        let set = parse_set(command.split(' ').nth(2).unwrap());
        let name = command.split('"').nth(1).unwrap();
        let selected = self.selected();
        let mut folders = self.all();
        if !folders.contains_key(name) {
            return vec![Step::finish("NO [TRYCREATE] no such folder")];
        }
        let from = folders.get_mut(&selected).unwrap();
        let mails: Vec<_> = from
            .mails
            .iter()
            .filter(|(uid, _)| contains(&set, **uid))
            .map(|(uid, mail)| (*uid, mail.clone()))
            .collect();
        let is_gmail = mails.iter().any(|(_, mail)| mail.gmail_id.is_some());
        if command.starts_with("UID MOVE") && !(is_gmail && selected == "All") {
            from.mails.retain(|uid, _| !contains(&set, *uid));
        }
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for (uid, mail) in mails {
            old.push(uid.to_string());
            if let Some(id) = mail.gmail_id {
                let is_same = |other: &Mail| other.gmail_id == Some(id);
                if name == "Trash" {
                    for folder in folders.values_mut() {
                        folder.mails.retain(|_, other| !is_same(other));
                    }
                } else if !folders["All"].mails.values().any(is_same) {
                    folders.get_mut("All").unwrap().add(mail.clone());
                }
                let to = &folders[name].mails;
                if let Some((uid, _)) = to.iter().find(|(_, other)| is_same(other)) {
                    new.push(uid.to_string());
                    continue;
                }
            }
            let to = folders.get_mut(name).unwrap();
            new.push(to.uid_next.unwrap().to_string());
            to.add(mail);
        }
        if old.is_empty() {
            return vec![Step::finish("OK nothing")];
        }
        let code = format!(
            "COPYUID {} {} {}",
            folders[name].uid_validity,
            old.join(","),
            new.join(",")
        );
        vec![
            Step::line(format!("* OK [{code}] x")),
            Step::finish("OK done"),
        ]
    }

    /// Carries out `UID EXPUNGE 1:3` or `EXPUNGE`.
    pub fn expunge(&self, command: &str) -> Vec<Step> {
        let set = command.strip_prefix("UID EXPUNGE ").map(parse_set);
        let mut folders = self.all();
        let folder = folders.get_mut(&self.selected()).unwrap();
        folder.mails.retain(|uid, mail| {
            let is_concerned = set.as_ref().is_none_or(|set| contains(set, *uid));
            !(is_concerned && mail.flags.contains(r"\Deleted"))
        });
        vec![Step::finish("OK done")]
    }

    /// Carries out a command that is about a folder, like `RENAME "Work" "Old"`.
    pub fn organize(&self, command: &str) -> Vec<Step> {
        let words: Vec<_> = command.split('"').collect();
        let name = words[1];
        let mut folders = self.all();
        let inner = format!("{name}/");
        let refused = match words[0].trim_end() {
            "CREATE" => {
                let is_known = folders.contains_key(name);
                if !is_known {
                    let folder = FakeFolder {
                        uid_validity: 100,
                        ..FakeFolder::new([])
                    };
                    folders.insert(name.to_owned(), folder);
                }
                is_known.then_some("ALREADYEXISTS")
            }
            "RENAME" if folders.contains_key(words[3]) => Some("ALREADYEXISTS"),
            "RENAME" if folders.contains_key(name) => {
                let names: Vec<_> = folders.keys().cloned().collect();
                for old in names {
                    if old == name || old.starts_with(&inner) {
                        let folder = folders.remove(&old).unwrap();
                        folders.insert(format!("{}{}", words[3], &old[name.len()..]), folder);
                    }
                }
                None
            }
            "DELETE" if folders.contains_key(name) => {
                assert_ne!(self.selected(), name, "it is open");
                *self.lost.lock().unwrap() += folders.remove(name).unwrap().mails.len();
                None
            }
            "SUBSCRIBE" => {
                self.subscribed.lock().unwrap().insert(name.to_owned());
                None
            }
            "UNSUBSCRIBE" => {
                self.subscribed.lock().unwrap().remove(name);
                None
            }
            _ => Some("NONEXISTENT"),
        };
        vec![Step::finish(match refused {
            Some(code) => format!("NO [{code}] impossible"),
            None => "OK done".to_owned(),
        })]
    }

    /// The names of all folders.
    pub fn names(&self) -> Vec<String> {
        self.all().keys().cloned().collect()
    }

    /// The subjects of the messages in a folder, without the common part, sorted.
    pub fn numbers(&self, folder: &str) -> Vec<u32> {
        let folders = self.all();
        let mails = folders[folder].mails.values();
        let number = |mail: &Mail| {
            let line = mail.headers.lines().next().unwrap();
            line.strip_prefix("Subject: Message ")
                .unwrap()
                .parse()
                .unwrap()
        };
        let mut numbers: Vec<_> = mails.map(number).collect();
        numbers.sort_unstable();
        numbers
    }

    pub fn flags(&self, folder: &str, uid: u32) -> String {
        self.all()[folder].mails[&uid].flags.clone()
    }

    fn burns(&self) -> bool {
        let mut fuse = self.fuse.lock().unwrap();
        match &mut *fuse {
            Some(0) => {
                *fuse = None;
                true
            }
            Some(left) => {
                *left -= 1;
                false
            }
            None => false,
        }
    }

    pub fn add(&self, folder: &str, mail: Mail) {
        self.all().get_mut(folder).unwrap().add(mail);
    }
}

fn describe(uid: u32, mail: &Mail, command: &str) -> String {
    let mut line = format!("* 1 FETCH (UID {uid}");
    if command.contains("FLAGS") {
        line += &format!(" FLAGS ({})", mail.flags);
    }
    if command.contains("INTERNALDATE") {
        let size = mail.headers.len() + mail.body.len();
        line += &format!(" INTERNALDATE \"{}\" RFC822.SIZE {size}", mail.date);
    }
    if command.contains("BODYSTRUCTURE") {
        line += &format!(" BODYSTRUCTURE {}", mail.structure);
    }
    if command.contains("HEADER.FIELDS") {
        let headers = &mail.headers;
        line += &format!(
            " BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{headers}",
            headers.len()
        );
    }
    if command.contains("BODY.PEEK[]") {
        let message = format!("{}{}", mail.headers, mail.body);
        line += &format!(" BODY[] {{{}}}\r\n{message}", message.len());
    }
    if let Some(id) = mail.gmail_id.filter(|_| command.contains("X-GM-MSGID")) {
        line += &format!(" X-GM-MSGID {id}");
    }
    line + ")"
}

/// Parses the UIDs of a command, as in `1:4,7`.
pub fn parse_set(text: &str) -> Vec<RangeInclusive<u32>> {
    let range = |part: &str| {
        let (start, end) = part.split_once(':').unwrap_or((part, part));
        start.parse().unwrap()..=end.parse().unwrap()
    };
    text.split(',').map(range).collect()
}

pub fn contains(set: &[RangeInclusive<u32>], uid: u32) -> bool {
    set.iter().any(|range| range.contains(&uid))
}
