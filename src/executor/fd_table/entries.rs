//! The descriptor map of [`super::FdTable`] and the two indexes that let
//! allocation and placement ask about it without scanning it.
//!
//! GNU gets both answers from the kernel: fcntl(fd, F_DUPFD,
//! SHELL_FD_BASE) (redir.c do_redirection_internal, REDIR_VARASSIGN)
//! finds the lowest free number in the descriptor bitmap, and dup2 needs
//! no search for who else is on a number.
//!
//! The indexes cannot go stale: they are reached only through the map's
//! own methods. Every way to change one entry records its number, every
//! other mutable access goes through `DerefMut` and discards the indexes,
//! and a query first re-reads what was recorded. A `&mut FdEntry` borrows
//! the map, so it has ended by the time a query can run.

use super::{FdEntry, FdReadEndpoint, FdWriteEndpoint};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};

/// Numbers recorded since the last query before a full rebuild is cheaper.
const PENDING_LIMIT: usize = 32;

/// Largest table whose index debug builds check against a rebuild.
#[cfg(debug_assertions)]
const DEBUG_CHECK_LIMIT: usize = 64;

#[derive(Debug, Clone, Default)]
pub(crate) struct FdEntries {
    map: BTreeMap<u32, FdEntry>,
    index: RefCell<Index>,
}

#[derive(Debug, Clone, Default)]
struct Index {
    /// Set by `DerefMut`: any entry may have changed.
    all_pending: bool,
    pending: Vec<u32>,
    /// Maximal runs of occupied numbers, first -> last inclusive.
    runs: BTreeMap<u32, u32>,
    /// Kernel number -> table numbers whose arms name it.
    holders: HashMap<usize, BTreeSet<u32>>,
    /// Table number -> the kernel numbers it is listed under.
    listed: HashMap<u32, [Option<usize>; 2]>,
}

/// The kernel numbers an entry's arms name: file-backed arms by their own
/// handle, the symbolic stdio arms by descriptor 0, 1 and 2. A query
/// re-checks the entry, so a retired or closed arm may stay listed.
fn named_handles(entry: &FdEntry) -> [Option<usize>; 2] {
    let read = match &entry.read {
        Some(FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
            Some(file.handle as usize)
        }
        Some(FdReadEndpoint::InheritedProcessStdin) => Some(0),
        _ => None,
    };
    let write = match &entry.write {
        Some(FdWriteEndpoint::File(file) | FdWriteEndpoint::CoprocStdin { fd: file, .. }) => {
            Some(file.handle as usize)
        }
        Some(FdWriteEndpoint::Stdout) => Some(1),
        Some(FdWriteEndpoint::Stderr) => Some(2),
        _ => None,
    };
    [read, write]
}

impl Index {
    fn note(&mut self, fd: u32) {
        if self.all_pending || self.pending.last() == Some(&fd) {
            return;
        }
        if self.pending.len() >= PENDING_LIMIT {
            self.all_pending = true;
            self.pending.clear();
        } else {
            self.pending.push(fd);
        }
    }

    fn refresh(&mut self, map: &BTreeMap<u32, FdEntry>) {
        if self.all_pending {
            self.all_pending = false;
            self.runs.clear();
            self.holders.clear();
            self.listed.clear();
            for (&fd, entry) in map {
                self.list(fd, entry);
            }
            return;
        }
        while let Some(fd) = self.pending.pop() {
            for handle in self.listed.remove(&fd).into_iter().flatten().flatten() {
                if let Some(fds) = self.holders.get_mut(&handle) {
                    fds.remove(&fd);
                    if fds.is_empty() {
                        self.holders.remove(&handle);
                    }
                }
            }
            self.vacate(fd);
            if let Some(entry) = map.get(&fd) {
                self.list(fd, entry);
            }
        }
    }

    fn list(&mut self, fd: u32, entry: &FdEntry) {
        let handles = named_handles(entry);
        for handle in handles.into_iter().flatten() {
            self.holders.entry(handle).or_default().insert(fd);
        }
        if handles != [None, None] {
            self.listed.insert(fd, handles);
        }
        if super::FdTable::occupied(entry) {
            self.occupy(fd);
        }
    }

    fn run_of(&self, fd: u32) -> Option<(u32, u32)> {
        let (&first, &last) = self.runs.range(..=fd).next_back()?;
        (fd <= last).then_some((first, last))
    }

    fn occupy(&mut self, fd: u32) {
        if self.run_of(fd).is_some() {
            return;
        }
        let first = match fd.checked_sub(1).and_then(|below| self.run_of(below)) {
            Some((first, _)) => first,
            None => fd,
        };
        let last = fd
            .checked_add(1)
            .and_then(|above| self.runs.remove(&above))
            .unwrap_or(fd);
        self.runs.insert(first, last);
    }

    fn vacate(&mut self, fd: u32) {
        let Some((first, last)) = self.run_of(fd) else {
            return;
        };
        self.runs.remove(&first);
        if first < fd {
            self.runs.insert(first, fd - 1);
        }
        if fd < last {
            self.runs.insert(fd + 1, last);
        }
    }
}

impl FdEntries {
    pub(crate) fn insert(&mut self, fd: u32, entry: FdEntry) -> Option<FdEntry> {
        self.index.get_mut().note(fd);
        self.map.insert(fd, entry)
    }

    pub(crate) fn remove(&mut self, fd: &u32) -> Option<FdEntry> {
        self.index.get_mut().note(*fd);
        self.map.remove(fd)
    }

    pub(crate) fn get_mut(&mut self, fd: &u32) -> Option<&mut FdEntry> {
        self.index.get_mut().note(*fd);
        self.map.get_mut(fd)
    }

    pub(crate) fn get_or_insert_with(
        &mut self,
        fd: u32,
        entry: impl FnOnce() -> FdEntry,
    ) -> &mut FdEntry {
        self.index.get_mut().note(fd);
        self.map.entry(fd).or_insert_with(entry)
    }

    fn query<T>(&self, ask: impl FnOnce(&Index) -> T) -> T {
        let mut index = self.index.borrow_mut();
        index.refresh(&self.map);
        // Small tables only: a rebuild per query is quadratic, and debug
        // builds run tests that open thousands of descriptors.
        #[cfg(debug_assertions)]
        if self.map.len() <= DEBUG_CHECK_LIMIT {
            let mut fresh = Index {
                all_pending: true,
                ..Index::default()
            };
            fresh.refresh(&self.map);
            assert_eq!(index.runs, fresh.runs, "stale occupied-fd index");
            assert_eq!(index.holders, fresh.holders, "stale fd holder index");
        }
        ask(&index)
    }

    /// The last number of the run of occupied numbers (see
    /// `FdTable::occupied`) that contains `fd`, or None when `fd` is free.
    pub(crate) fn occupied_through(&self, fd: u32) -> Option<u32> {
        self.query(|index| index.run_of(fd).map(|(_, last)| last))
    }

    /// The table numbers, ascending, whose arms name kernel number
    /// `handle`. A superset filtered by nothing: the caller re-checks.
    #[cfg(any(unix, test))]
    pub(crate) fn naming(&self, handle: crate::fd::HANDLE) -> Vec<u32> {
        self.query(|index| {
            index
                .holders
                .get(&(handle as usize))
                .map(|fds| fds.iter().copied().collect())
                .unwrap_or_default()
        })
    }
}

impl Deref for FdEntries {
    type Target = BTreeMap<u32, FdEntry>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl DerefMut for FdEntries {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let index = self.index.get_mut();
        index.all_pending = true;
        index.pending.clear();
        &mut self.map
    }
}

impl<'a> IntoIterator for &'a FdEntries {
    type Item = (&'a u32, &'a FdEntry);
    type IntoIter = std::collections::btree_map::Iter<'a, u32, FdEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(write: FdWriteEndpoint) -> FdEntry {
        FdEntry {
            read: None,
            write: Some(write),
            closed: false,
            dynamic: false,
        }
    }

    #[test]
    fn runs_and_holders_follow_every_kind_of_mutation() {
        let mut entries = FdEntries::default();
        for fd in [10, 11, 13] {
            entries.insert(fd, open(FdWriteEndpoint::Stdout));
        }
        assert_eq!(entries.occupied_through(10), Some(11));
        assert_eq!(entries.occupied_through(12), None);
        entries.insert(12, open(FdWriteEndpoint::Stderr));
        assert_eq!(entries.occupied_through(10), Some(13));
        entries.get_mut(&11).unwrap().closed = true;
        assert_eq!(entries.occupied_through(10), Some(10));
        entries.remove(&10);
        assert_eq!(entries.occupied_through(10), None);
        for entry in entries.values_mut() {
            entry.write = Some(FdWriteEndpoint::Stderr);
        }
        assert_eq!(entries.naming(2 as crate::fd::HANDLE), vec![11, 12, 13]);
        for fd in 20..100 {
            entries.insert(fd, open(FdWriteEndpoint::Stdout));
        }
        assert_eq!(entries.occupied_through(20), Some(99));
    }
}
