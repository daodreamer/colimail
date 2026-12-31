//! The latest actions of the user on messages, to be able to undo them. Only kept in memory.

use std::collections::VecDeque;

use mail_store::{moves::Origin, sorting::Correction};
use serde::Serialize;
use ts_rs::TS;

use crate::sync::Way;

/// How many steps can be undone.
const STEPS: usize = 20;
/// How many messages all of these can have together, besides those of the last one.
const MESSAGES: usize = 100_000;

/// What was done with messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UndoKind {
    Archive,
    Move,
    Junk,
    NotJunk,
    Delete,
    /// Put among the promotions.
    Promotion,
    /// Put from there in the inbox.
    NotPromotion,
}

impl From<Way> for UndoKind {
    fn from(way: Way) -> Self {
        match way {
            Way::To(_) => Self::Move,
            Way::Archive => Self::Archive,
            Way::Junk { is_junk: true } => Self::Junk,
            Way::Junk { is_junk: false } => Self::NotJunk,
            Way::Delete { .. } => Self::Delete,
        }
    }
}

/// Something that can be undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
pub struct Undoable {
    /// Later ones have higher IDs.
    pub id: i64,
    pub kind: UndoKind,
    pub messages: u32,
}

/// What came of undoing something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undone {
    pub kind: UndoKind,
    /// The messages that are where they were before.
    pub messages: Vec<i64>,
    /// How many are not: somebody has moved them on, or their old folder is gone.
    pub left: u32,
}

pub(crate) struct Step {
    id: i64,
    pub kind: UndoKind,
    /// Where moved messages were.
    pub origins: Vec<Origin>,
    /// What the user had said before about where messages belong.
    pub corrections: Vec<Correction>,
}

impl Step {
    fn messages(&self) -> usize {
        let corrected = self.corrections.iter().map(Correction::messages);
        self.origins.len() + corrected.sum::<usize>()
    }
}

/// The latest steps, the last one at the end.
#[derive(Default)]
pub(crate) struct History {
    steps: VecDeque<Step>,
    last_id: i64,
}

impl History {
    /// Nothing can be undone about messages that are gone for good.
    pub fn add(&mut self, kind: UndoKind, origins: Vec<Origin>) {
        if !origins.is_empty() {
            self.push(kind, origins, Vec::new());
        }
    }

    pub fn add_corrections(&mut self, kind: UndoKind, mut corrections: Vec<Correction>) {
        corrections.retain(|correction| !correction.is_empty());
        if !corrections.is_empty() {
            self.push(kind, Vec::new(), corrections);
        }
    }

    fn push(&mut self, kind: UndoKind, origins: Vec<Origin>, corrections: Vec<Correction>) {
        self.last_id += 1;
        self.steps.push_back(Step {
            id: self.last_id,
            kind,
            origins,
            corrections,
        });
        while self.steps.len() > STEPS
            || self.steps.len() > 1
                && self.steps.iter().map(Step::messages).sum::<usize>() > MESSAGES
        {
            self.steps.pop_front();
        }
    }

    pub fn last(&self) -> Option<Undoable> {
        self.steps.back().map(|step| Undoable {
            id: step.id,
            kind: step.kind,
            messages: u32::try_from(step.messages()).unwrap_or(u32::MAX),
        })
    }

    /// Removes the step with this ID, or the last one.
    pub fn take(&mut self, id: Option<i64>) -> Option<Step> {
        match id {
            Some(id) => {
                let index = self.steps.iter().position(|step| step.id == id)?;
                self.steps.remove(index)
            }
            None => self.steps.pop_back(),
        }
    }

    pub fn put_back(&mut self, step: Step) {
        let index = self.steps.partition_point(|other| other.id < step.id);
        self.steps.insert(index, step);
    }
}
