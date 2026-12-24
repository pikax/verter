//! Files a workspace owner answers for on demand.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

/// Read-only access to files the workspace owner holds, addressed by
/// canonical path.
pub trait SuppliedFileSource: Send + Sync {
    /// The file's text, or `None` when there is no such file.
    fn read(&self, canonical_id: &str) -> Option<Arc<str>>;
}

type Answer = Arc<OnceLock<Option<Arc<str>>>>;

/// A [`SuppliedFileSource`] whose answers are fixed once given.
///
/// Each path is asked for at most once, whichever thread or subsystem needs it
/// first, so one instance describes one unchanging set of files. A new version
/// of the files needs a new instance (and a new workspace).
pub struct SuppliedFiles {
    source: Arc<dyn SuppliedFileSource>,
    answers: Mutex<BTreeMap<String, Answer>>,
}

impl SuppliedFiles {
    /// Serve files from `source`.
    pub fn new(source: Arc<dyn SuppliedFileSource>) -> Self {
        Self {
            source,
            answers: Mutex::default(),
        }
    }

    /// The text of the file at `canonical_id`.
    pub fn read(&self, canonical_id: &str) -> Option<Arc<str>> {
        let answer = {
            let mut answers = self.answers.lock();
            match answers.get(canonical_id) {
                Some(answer) => Arc::clone(answer),
                None => Arc::clone(answers.entry(canonical_id.to_owned()).or_default()),
            }
        };
        // Outside the map lock: a slow answer delays only its own readers.
        answer
            .get_or_init(|| self.source.read(canonical_id))
            .clone()
    }

    /// Every path asked for so far in path order, with whether it was found.
    pub fn requested(&self) -> Vec<(String, bool)> {
        self.answers
            .lock()
            .iter()
            .filter_map(|(path, answer)| Some((path.clone(), answer.get()?.is_some())))
            .collect()
    }
}
