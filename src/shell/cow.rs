//! Copy-on-write store handles — the fork copy at store granularity
//! (rubash#2245).
//!
//! GNU runs every subshell-shaped boundary in a forked child
//! (subst.c:7143 `command_substitute`, execute_cmd.c:1576
//! `execute_in_subshell`), and the kernel's copy-on-write page sharing
//! makes the child's copy of the shell tables free until a page is
//! written: a child that only reads the parent's variables, functions,
//! aliases or traps pays nothing for them. rubash runs those boundaries
//! in-process, and `ShellState::clone` IS the fork copy (see the module
//! docs of `state.rs`). `CowStore<T>` gives that copy the same
//! pay-on-write profile per store: cloning a handle bumps a reference
//! count, and the first mutable access through a SHARED handle
//! (`DerefMut`, i.e. `Rc::make_mut`) detaches a private deep copy before
//! the write lands. No write through one handle is ever observable
//! through another, so every boundary keeps exactly the value semantics
//! of the deep clone this replaces — only when (and whether) the copy is
//! paid changes.
//!
//! Soundness contract for `T`: every mutation of a `T` must need
//! `&mut T`. A store with interior mutability reachable through `&T`
//! (`Cell`, `RefCell`, a shared `Rc<RefCell<..>>` value) would let one
//! handle write the other's copy without passing the `make_mut` choke,
//! so such fields stay outside `CowStore` and keep their field-by-field
//! treatment in `ShellState::clone`. Values that hold `Rc` handles to
//! IMMUTABLE data (the `Rc<Ast>` function bodies) are fine — the deep
//! clone shared those too. No `Weak` handle is ever created, so a strong
//! count of one proves exclusive ownership.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

/// A value-semantic store whose clones share storage until one of them
/// writes (see the module docs).
pub(crate) struct CowStore<T>(Rc<T>);

impl<T> CowStore<T> {
    pub(crate) fn new(value: T) -> Self {
        CowStore(Rc::new(value))
    }

    /// Whether another handle currently shares this store, i.e. whether
    /// the next mutable access would copy it.
    pub(crate) fn is_shared(this: &Self) -> bool {
        Rc::strong_count(&this.0) > 1
    }

    /// Whether two handles still name the same storage — no write has
    /// separated them since one was cloned from the other, so their
    /// contents are identical without comparing them.
    pub(crate) fn ptr_eq(a: &Self, b: &Self) -> bool {
        Rc::ptr_eq(&a.0, &b.0)
    }
}

impl<T> Clone for CowStore<T> {
    /// O(1): the fork copy shares storage; see `DerefMut` for the copy.
    fn clone(&self) -> Self {
        CowStore(Rc::clone(&self.0))
    }
}

impl<T: Default> Default for CowStore<T> {
    fn default() -> Self {
        CowStore::new(T::default())
    }
}

impl<T> From<T> for CowStore<T> {
    fn from(value: T) -> Self {
        CowStore::new(value)
    }
}

impl<T> Deref for CowStore<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for CowStore<T> {
    /// The write choke: a shared store is copied here, once, before the
    /// caller can mutate it; an exclusively owned store is handed out in
    /// place.
    fn deref_mut(&mut self) -> &mut T {
        Rc::make_mut(&mut self.0)
    }
}

impl<T: fmt::Debug> fmt::Debug for CowStore<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: PartialEq> PartialEq for CowStore<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq> Eq for CowStore<T> {}

impl<A, T: FromIterator<A>> FromIterator<A> for CowStore<T> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self {
        CowStore::new(iter.into_iter().collect())
    }
}

impl<'a, T> IntoIterator for &'a CowStore<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        let inner: &'a T = &self.0;
        IntoIterator::into_iter(inner)
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut CowStore<T>
where
    &'a mut T: IntoIterator,
{
    type Item = <&'a mut T as IntoIterator>::Item;
    type IntoIter = <&'a mut T as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        let inner: &'a mut T = Rc::make_mut(&mut self.0);
        IntoIterator::into_iter(inner)
    }
}

#[cfg(test)]
mod tests {
    use super::CowStore;
    use std::collections::HashMap;

    #[test]
    fn issue2245_clone_shares_until_first_write() {
        let mut parent: CowStore<HashMap<String, String>> = CowStore::default();
        parent.insert("x".to_string(), "parent".to_string());
        let mut child = parent.clone();
        assert!(CowStore::ptr_eq(&parent, &child), "clone must not copy");
        assert!(CowStore::is_shared(&parent));

        // Reads never detach.
        assert_eq!(child.get("x").map(String::as_str), Some("parent"));
        assert!(CowStore::ptr_eq(&parent, &child));

        // The first write detaches the child's private copy; the parent
        // never observes it (the fork boundary's value semantics).
        child.insert("x".to_string(), "child".to_string());
        child.insert("y".to_string(), "child-only".to_string());
        assert!(!CowStore::ptr_eq(&parent, &child));
        assert!(!CowStore::is_shared(&parent));
        assert_eq!(parent.get("x").map(String::as_str), Some("parent"));
        assert!(parent.get("y").is_none());
        assert_eq!(child.get("x").map(String::as_str), Some("child"));
    }

    #[test]
    fn issue2245_exclusive_write_does_not_copy() {
        let mut store: CowStore<Vec<u32>> = CowStore::new(vec![1, 2]);
        let before: *const Vec<u32> = &*store;
        store.push(3);
        let after: *const Vec<u32> = &*store;
        assert_eq!(before, after, "an unshared store is written in place");
        assert_eq!(*store, vec![1, 2, 3]);
    }

    #[test]
    fn issue2245_iteration_forms_follow_the_choke() {
        let mut parent: CowStore<Vec<String>> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        let mut child = parent.clone();
        let shared: Vec<&String> = (&child).into_iter().collect();
        assert_eq!(shared.len(), 2);
        assert!(CowStore::ptr_eq(&parent, &child));
        for item in &mut child {
            item.push('!');
        }
        assert_eq!(*child, vec!["a!".to_string(), "b!".to_string()]);
        assert_eq!(*parent, vec!["a".to_string(), "b".to_string()]);
        // The parent regained exclusive ownership once the child copied.
        parent.push("c".to_string());
        assert_eq!(parent.len(), 3);
    }
}
