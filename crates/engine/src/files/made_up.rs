//! A disk in memory that forgets in a power cut whatever a real one may forget.

use std::{
    collections::BTreeMap,
    io, mem,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use types::{Random, Repeatable};

use super::{Files, parent};

/// Copies are the same disk.
#[derive(Clone, Default)]
pub struct MadeUp(Arc<Mutex<State>>);

struct State {
    /// As the program sees it.
    names: Names,
    /// What a power cut leaves in any case.
    kept: Names,
    /// What has happened to names since their folder was saved.
    changes: Vec<Change>,
    contents: Vec<Content>,
    /// How many there were.
    steps: usize,
    fails: Range<usize>,
    panics: bool,
    panics_at: Option<String>,
    hides_names: bool,
    /// For all files together.
    room: usize,
    meanwhile: Option<Box<dyn FnMut() + Send>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            names: Names::new(),
            kept: Names::new(),
            changes: Vec::new(),
            contents: Vec::new(),
            steps: 0,
            fails: 0..0,
            panics: false,
            panics_at: None,
            hides_names: false,
            room: usize::MAX,
            meanwhile: None,
        }
    }
}

type Names = BTreeMap<String, Node>;

#[derive(Debug, Clone, Copy)]
enum Node {
    Folder,
    /// The place of its content.
    File(usize),
}

#[derive(Default)]
struct Content {
    bytes: Vec<u8>,
    /// How it begins after a power cut in any case. Never longer than `bytes`.
    kept: Vec<u8>,
}

#[derive(Clone)]
enum Change {
    Add(String, Node),
    Rename(String, String, Node),
    Remove(String),
}

impl Change {
    fn is_in(&self, folder: &str) -> bool {
        let (Self::Add(path, _) | Self::Rename(path, ..) | Self::Remove(path)) = self;
        parent(path) == folder
    }

    fn apply(self, names: &mut Names) {
        match self {
            Self::Add(path, node) => {
                names.insert(path, node);
            }
            Self::Rename(from, to, node) => {
                names.remove(&from);
                names.insert(to, node);
            }
            Self::Remove(path) => {
                names.remove(&path);
            }
        }
    }
}

fn nothing_there() -> io::Error {
    io::ErrorKind::NotFound.into()
}

/// One of the numbers below `end`.
pub fn any(random: &mut Repeatable, end: usize) -> usize {
    let mut bytes = [0; 8];
    random.fill(&mut bytes);
    usize::from_le_bytes(bytes) % end
}

impl State {
    /// Whether this step goes well.
    fn step(&mut self) -> io::Result<()> {
        assert!(!mem::take(&mut self.panics), "on purpose");
        let fails = self.fails.contains(&self.steps);
        self.steps += 1;
        match fails {
            true => Err(io::Error::other("this step fails")),
            false => Ok(()),
        }
    }

    fn change(&mut self, change: Change) {
        change.clone().apply(&mut self.names);
        self.changes.push(change);
    }

    fn used(&self) -> usize {
        let used = self.names.values().map(|node| match node {
            Node::File(n) => self.contents[*n].bytes.len(),
            Node::Folder => 0,
        });
        used.sum()
    }

    fn has_folder(&self, path: &str) -> bool {
        path.is_empty() || matches!(self.names.get(path), Some(Node::Folder))
    }

    fn content(&mut self, path: &str) -> io::Result<&mut Content> {
        match self.names.get(path) {
            Some(Node::File(n)) => Ok(&mut self.contents[*n]),
            Some(Node::Folder) => Err(io::ErrorKind::IsADirectory.into()),
            None => Err(nothing_there()),
        }
    }

    fn add(&mut self, path: &str, node: Node) -> io::Result<()> {
        if !self.has_folder(parent(path)) {
            return Err(nothing_there());
        }
        if self.names.contains_key(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.change(Change::Add(path.into(), node));
        Ok(())
    }
}

impl MadeUp {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Everything on this disk takes until this is dropped.
    pub fn hang(&self) -> impl Sized + '_ {
        self.state()
    }

    /// The next step ends in a panic.
    pub fn panic(&self) {
        self.state().panics = true;
    }

    /// Whoever reads this file from now on ends in a panic.
    pub fn panic_at(&self, path: &str) {
        self.state().panics_at = Some(path.into());
    }

    /// From now on, nobody can say which files there are.
    pub fn hide_names(&self) {
        self.state().hides_names = true;
    }

    /// And from now on it says so again.
    pub fn show_names(&self) {
        self.state().hides_names = false;
    }

    /// How many steps there were.
    pub fn steps(&self) -> usize {
        self.state().steps
    }

    /// These of the next steps fail, counted from 0. `0..0`: none.
    pub fn fail(&self, steps: Range<usize>) {
        let mut state = self.state();
        let now = state.steps;
        state.fails = now + steps.start..now.saturating_add(steps.end);
    }

    /// How many bytes all files have.
    pub fn used(&self) -> usize {
        self.state().used()
    }

    /// They get no more than this.
    pub fn limit(&self, bytes: usize) {
        self.state().room = bytes;
    }

    /// Happens each time that something is saved, while the disk is still busy with it.
    pub fn meanwhile(&self, happens: impl FnMut() + Send + 'static) {
        self.state().meanwhile = Some(Box::new(happens));
    }

    /// Changes a file behind the back of the engine.
    pub fn damage(&self, path: &str, change: impl FnOnce(&mut Vec<u8>)) {
        let mut state = self.state();
        let content = state.content(path).unwrap();
        change(&mut content.bytes);
        content.kept = content.bytes.clone();
    }

    /// Every file and folder.
    pub fn all(&self) -> Vec<String> {
        self.state().names.keys().cloned().collect()
    }

    /// What is there when the power is back. Whatever was not saved may be there, or not, or in
    /// part.
    pub fn power_cut(&self, random: &mut Repeatable) -> Self {
        let old = self.state();
        let mut names = old.kept.clone();
        for change in &old.changes {
            if any(random, 2) == 0 {
                change.clone().apply(&mut names);
            }
        }
        // Without its folder, nobody finds a file.
        let all = names.clone();
        names.retain(|path, _| {
            let mut folder = parent(path);
            while !folder.is_empty() {
                if !matches!(all.get(folder), Some(Node::Folder)) {
                    return false;
                }
                folder = parent(folder);
            }
            true
        });
        let contents = old.contents.iter().map(|content| {
            let mut bytes = content.kept.clone();
            let rest = &content.bytes[bytes.len()..];
            let (part, zeros) = rest.split_at(any(random, rest.len() + 1));
            bytes.extend(part);
            // Some disks know how long a file is, and not what is in it.
            if any(random, 3) == 0 {
                bytes.extend(zeros.iter().map(|_| 0));
            }
            let kept = bytes.clone();
            Content { bytes, kept }
        });
        Self(Arc::new(Mutex::new(State {
            kept: names.clone(),
            names,
            contents: contents.collect(),
            ..State::default()
        })))
    }
}

impl Files for MadeUp {
    fn read(&self, path: &str, most: usize) -> io::Result<Option<Vec<u8>>> {
        let mut state = self.state();
        assert_ne!(state.panics_at.as_deref(), Some(path), "on purpose");
        match state.content(path) {
            Ok(content) if content.bytes.len() > most => Err(io::Error::other("it is too long")),
            Ok(content) => Ok(Some(content.bytes.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn names(&self, folder: &str) -> io::Result<Vec<String>> {
        let state = self.state();
        if state.hides_names {
            return Err(io::Error::other("it does not say"));
        }
        let inside = state.names.keys().filter(|path| parent(path) == folder);
        let name = |path: &String| path.rsplit('/').next().unwrap().to_owned();
        Ok(inside.map(name).collect())
    }

    fn create(&self, path: &str) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        let node = Node::File(state.contents.len());
        state.contents.push(Content::default());
        state.add(path, node)
    }

    fn append(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        let room = state.room.saturating_sub(state.used());
        let step = state.step().and_then(|()| match bytes.len() > room {
            true => Err(io::ErrorKind::StorageFull.into()),
            false => Ok(()),
        });
        let written = if step.is_ok() {
            bytes
        } else {
            &bytes[..room.min(bytes.len() / 2)]
        };
        state.content(path)?.bytes.extend(written);
        step
    }

    fn write_over(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        let content = state.content(path)?;
        content.bytes[..bytes.len()].copy_from_slice(bytes);
        // Nobody knows what is there until it is saved again.
        content.kept.clear();
        Ok(())
    }

    fn size(&self, path: &str) -> io::Result<Option<u64>> {
        match self.state().content(path) {
            Ok(content) => Ok(Some(content.bytes.len() as u64)),
            Err(_) => Ok(None),
        }
    }

    fn save(&self, path: &str) -> io::Result<()> {
        let mut state = self.state();
        let step = state.step();
        if let Some(happens) = &mut state.meanwhile {
            happens();
        }
        if state.has_folder(path) {
            step?;
            let state = &mut *state;
            let changes = state.changes.drain(..);
            let (saved, others): (Vec<_>, _) = changes.partition(|change| change.is_in(path));
            state.changes = others;
            for change in saved {
                change.apply(&mut state.kept);
            }
            return Ok(());
        }
        let content = state.content(path)?;
        let rest = content.bytes[content.kept.len()..].iter();
        match step {
            Ok(()) => content.kept = content.bytes.clone(),
            // Linux forgets what it could not write, and the next attempt goes well all the same.
            Err(_) => content.kept.extend(rest.map(|_| 0)),
        }
        step
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        assert_eq!(parent(from), parent(to), "within one folder");
        let node = *state.names.get(from).ok_or_else(nothing_there)?;
        state.change(Change::Rename(from.into(), to.into(), node));
        Ok(())
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        if state.names.contains_key(path) {
            state.change(Change::Remove(path.into()));
        }
        Ok(())
    }

    fn make_folder(&self, path: &str) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        match state.has_folder(path) {
            true => Ok(()),
            false => state.add(path, Node::Folder),
        }
    }

    fn remove_folder(&self, path: &str) -> io::Result<()> {
        let mut state = self.state();
        state.step()?;
        if state.names.keys().any(|it| parent(it) == path) {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        if state.has_folder(path) {
            state.change(Change::Remove(path.into()));
        }
        Ok(())
    }

    fn free(&self) -> io::Result<u64> {
        let state = self.state();
        Ok(state.room.saturating_sub(state.used()) as u64)
    }
}
