use super::*;

/// Parsed completion specification (pcomplib.c COMPSPEC; complete.def
/// complete_builtin builds it at lines 468-478).
#[derive(Clone, Debug, Default)]
pub(crate) struct Compspec {
    /// Identity of the registry entry, including replacements in place.
    /// GNU pcomplete.c:1504 compares COMPSPEC pointers across a retry.
    pub(crate) registration: u64,
    pub(crate) actions: u64,
    pub(crate) options: u64,
    pub(crate) globpat: Option<String>,
    pub(crate) words: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) suffix: Option<String>,
    pub(crate) filterpat: Option<String>,
    pub(crate) command: Option<String>,
    pub(crate) funcname: Option<String>,
}

impl Compspec {
    pub(crate) fn from_parsed(p: &ParsedCompletionOptions) -> Self {
        Compspec {
            registration: 0,
            actions: p.actions,
            options: p.options,
            globpat: p.globpat.clone(),
            words: p.words.clone(),
            prefix: p.prefix.clone(),
            suffix: p.suffix.clone(),
            filterpat: p.filterpat.clone(),
            command: p.command.clone(),
            funcname: p.funcname.clone(),
        }
    }
}

/// One job-table entry as the completion actions see it: the candidate
/// name (the job command's first word) plus the job's process state.
/// GNU's `job` / `running` / `stopped` actions filter ONE job list by
/// status (pcomplete.c:570-585 it_init_jobs / it_init_running /
/// it_init_stopped, all over it_init_joblist with filter -1 = all,
/// 0 = running only, 1 = stopped only), so the state has to travel
/// with the name — a bare name list cannot answer the running/stopped
/// arms (rubash#2584).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobCandidate {
    pub name: String,
    pub state: crate::jobs::ProcessState,
}

/// pcomplete.c:1458-1477 pcomp_set_readline_variables over a set of
/// COPT_* option bits: the five insert/display faces the host editor
/// consumes (rubash#2573). Callers pass the EFFECTIVE bits — the
/// governing spec's options with any compopt mutations folded in
/// (rubash#2572) — exactly as bashline.c passes the used compspec's
/// options including the pcomp_curcs mutations.
pub(crate) fn completion_policy(options: u64) -> crate::api::capabilities::CompletionPolicy {
    crate::api::capabilities::CompletionPolicy {
        filename_completion_desired: options & COPT_FILENAMES != 0,
        full_quoting_desired: options & COPT_FULLQUOTE != 0,
        suppress_append: options & COPT_NOSPACE != 0,
        filename_quoting_desired: options & COPT_NOQUOTE == 0,
        sort_matches: options & COPT_NOSORT == 0,
        // The filenames-intent bit needs more than the option
        // bits (the attempt's generation, not just its options),
        // so the detailed pipeline sets it after this call;
        // the option-only construction defaults it off.
        filenames_intent: false,
    }
}

// ---------------------------------------------------------------------------
// Completion registry (pcomplib.c prog_completes over hashlib.c).
// ---------------------------------------------------------------------------

/// pcomplib.c: COMPLETE_HASH_BUCKETS 512 (must be power of two).
const COMPLETE_HASH_BUCKETS: usize = 512;
/// hashlib.c HASH_REHASH_MULTIPLIER / HASH_REHASH_FACTOR.
const HASH_REHASH_MULTIPLIER: usize = 4;
const HASH_REHASH_FACTOR: usize = 2;

/// Registration table reproducing bash's hash table so iteration order
/// (complete -p / bare complete) matches GNU exactly: buckets ascend
/// 0..nbuckets, each chain runs head (most recently inserted) to tail, and
/// re-registering an existing name replaces the value in place without moving
/// it (hashlib.c hash_insert). The created flag models progcomp_remove
/// succeeding while prog_completes is still NULL (before the first insertion,
/// surviving progcomp_flush).
#[derive(Debug, Clone)]
pub(crate) struct CompletionRegistry {
    buckets: Vec<Vec<(String, Compspec)>>,
    nentries: usize,
    last_registration: u64,
    created: bool,
}

impl CompletionRegistry {
    pub(crate) fn new() -> Self {
        CompletionRegistry {
            buckets: vec![Vec::new(); COMPLETE_HASH_BUCKETS],
            nentries: 0,
            last_registration: 0,
            created: false,
        }
    }

    /// hashlib.c hash_string: FNV-1a over the bytes; char is signed on the
    /// reference platform so bytes >= 0x80 sign-extend.
    fn hash_string(s: &str) -> u32 {
        const FNV_OFFSET: u32 = 2166136261;
        let mut i: u32 = FNV_OFFSET;
        for b in s.bytes() {
            i = i
                .wrapping_add(i << 1)
                .wrapping_add(i << 4)
                .wrapping_add(i << 7)
                .wrapping_add(i << 8)
                .wrapping_add(i << 24);
            i ^= (b as i8) as i32 as u32;
        }
        i
    }

    fn bucket_of(name: &str, nbuckets: usize) -> usize {
        (Self::hash_string(name) as usize) & (nbuckets - 1)
    }

    /// hashlib.c hash_rehash: walk old buckets ascending, chain head to tail,
    /// prepending each item into its new bucket.
    fn grow(&mut self) {
        let new_len = self.buckets.len() * HASH_REHASH_MULTIPLIER;
        let old = std::mem::replace(&mut self.buckets, vec![Vec::new(); new_len]);
        for chain in old {
            for (name, spec) in chain {
                let b = Self::bucket_of(&name, self.buckets.len());
                self.buckets[b].insert(0, (name, spec));
            }
        }
    }

    pub(crate) fn insert(&mut self, name: &str, mut spec: Compspec) {
        self.last_registration = self.last_registration.wrapping_add(1);
        spec.registration = self.last_registration;
        self.created = true;
        if self.nentries >= self.buckets.len() * HASH_REHASH_FACTOR {
            self.grow();
        }
        let b = Self::bucket_of(name, self.buckets.len());
        let bucket = &mut self.buckets[b];
        if let Some(slot) = bucket.iter_mut().find(|(k, _)| k == name) {
            slot.1 = spec;
            return;
        }
        bucket.insert(0, (name.to_string(), spec));
        self.nentries += 1;
    }

    /// True when the name was removed (or the table was never created);
    /// false means "no completion specification" for this name.
    pub(crate) fn remove(&mut self, name: &str) -> bool {
        if !self.created {
            return true;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        let before = self.buckets[b].len();
        self.buckets[b].retain(|(k, _)| k != name);
        if self.buckets[b].len() != before {
            self.nentries -= 1;
            true
        } else {
            false
        }
    }

    /// pcomplib.c progcomp_flush (complete -r with no names): the entries go
    /// away, the table itself stays allocated.
    pub(crate) fn flush(&mut self) {
        for chain in &mut self.buckets {
            chain.clear();
        }
        self.nentries = 0;
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Compspec> {
        if !self.created {
            return None;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        self.buckets[b]
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    /// Mutable progcomp_search (pcomplib.c:266) for compopt's in-place
    /// option updates (complete.def:901-909 pcomp_set_compspec_options).
    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut Compspec> {
        if !self.created {
            return None;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        self.buckets[b]
            .iter_mut()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    /// hashlib.c hash_walk order: bucket index ascending, chain head first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Compspec)> {
        self.buckets.iter().flatten().map(|(k, v)| (k, v))
    }
}
