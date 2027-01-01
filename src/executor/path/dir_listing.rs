//! Cached directory listings and miss-confirmation probes for `PATH` lookup.

use super::*;

/// One directory's file-name listing, exact case plus an ASCII-lowercase
/// fold map (the type exists on all targets: the cache struct carries it
/// unconditionally; only the Windows walk populates and consults it).
#[cfg_attr(unix, allow(dead_code))]
pub(super) struct DirListing {
    /// On-disk file names, byte-exact.
    #[cfg_attr(unix, allow(dead_code))]
    exact: HashSet<String>,
    /// ASCII-lowercased name -> on-disk spelling. NTFS keeps at most one
    /// name per lowercase key in a case-insensitive directory; the map only
    /// serves the extension-case fallback, never the command stem.
    #[cfg_attr(unix, allow(dead_code))]
    fold: HashMap<String, String>,
}

/// Cached name listing of one directory (rubash#159, case policy rubash#799).
///
/// GNU bash stats each PATH-element/name candidate directly
/// (findcmd.c:623 find_user_command_in_path -> find_in_path_element ->
/// file_status, findcmd.c:113); on Linux that is a microsecond syscall, but
/// on Windows the equivalent walk is one CreateFile per candidate per
/// directory, which costs milliseconds across a realistic PATH x PATHEXT
/// grid. One read_dir per directory replaces the grid and is remembered
/// for the life of the fingerprint.
///
/// Case contract (rubash#799, stem relaxed by rubash#1283 — owner ruling
/// 2026-10-22). GNU findcmd.c joins the command NAME onto each PATH element
/// and stats the result — findcmd.c:580-586 accepts the first regular
/// executable file whose NAME matches byte-for-byte (on a case-sensitive fs
/// `r` and `R` are different commands). The Windows namespace folds case
/// (System32 itself ships `PING.EXE` / `NETSTAT.EXE` / `TRACERT.EXE` /
/// `HOSTNAME.EXE`), so byte-exactness cannot be transplanted whole: the
/// walk keeps GNU's shape but compares the way the volume answers.
///
/// * `exact` answers the probe for the candidate's literal spelling and
///   keeps byte-equal names winning within a directory.
/// * `fold` admits the two Windows-native deviations that have no GNU
///   analogue — the STEM compares ASCII-case-insensitively (lowercase
///   `ping` reaches an on-disk `PING.EXE`, mirroring every Windows shell:
///   CMD, PowerShell, msys bash all fold; the #799 harvest hang — a
///   gitconfig alias `r = …` launching GNU R's interpreter — is accepted
///   again as the price of that parity, same as Git Bash) and the appended
///   EXTENSION compares ASCII-case-insensitively (`R` still runs an on-disk
///   `R.EXE`; extension case is a PATHEXT-form artifact, not part of the
///   command name). The RESOLVED spelling is always the on-disk one.
///   Extensionless on-disk names have no extension arm and still answer
///   only their literal spelling.
///
/// The listing is a cache, not an oracle: before a miss is concluded every
/// candidate name is stat'ed directly, and a probe hit re-reads the
/// directory it hit in (rubash#392, `confirm_listing_miss` below) -- `wpm`
/// replaces command links by unlink+create (WinuxCmd#1188, #1206), so a
/// listing read while a link was absent must not keep answering "absent".
/// Inside a fingerprint, hits
/// (`results`) stay memoized; misses do not. An unreadable directory
/// (missing PATH entry, permission denial) yields an empty listing --
/// exactly the set of names the per-candidate stat walk would have found
/// there: none. `cache` must already be verified against the current
/// fingerprint by the caller.
#[cfg(not(unix))]
fn cached_dir_listing(cache: &mut CommandLookupCache, directory: &Path) -> Arc<DirListing> {
    if let Some(listing) = cache.listings.get(directory) {
        return Arc::clone(listing);
    }
    let listing = Arc::new(read_dir_listing(directory));
    if cache.listings.len() >= 512 {
        cache.listings.clear();
    }
    cache
        .listings
        .insert(directory.to_path_buf(), Arc::clone(&listing));
    listing
}

/// Enumerate one directory into a `DirListing`. An unreadable directory
/// yields an empty listing (see `cached_dir_listing`).
#[cfg(not(unix))]
fn read_dir_listing(directory: &Path) -> DirListing {
    let mut listing = DirListing {
        exact: HashSet::new(),
        fold: HashMap::new(),
    };
    fs::read_dir(directory)
        .map(|entries| {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let lower = name.to_ascii_lowercase();
                listing.fold.entry(lower).or_insert_with(|| name.clone());
                listing.exact.insert(name);
            }
        })
        .ok();
    listing
}

/// One probe candidate for the listing-assisted PATH walk: the file name the
/// directory listing is asked about (exact spelling for the byte-equal
/// arm, rubash#799 as relaxed by #1283), its ASCII-lowercase form for the
/// stem/extension-case
/// fallback, and the spelled file name to join onto a directory when the
/// listing claims it. Built ONCE per lookup, not per directory: GNU
/// findcmd.c:623 find_user_command_in_path passes the same NAME to
/// find_in_path_element for every directory, and the candidate set is a pure
/// function of NAME and PATHEXT order. The candidate order (bare first for
/// extension-carrying names, extensions first otherwise, bare last) and the
/// `with_extension` spellings are byte-identical to the per-directory
/// `executable_candidate_listed` this replaces — only the per-directory
/// `dir.join(name)` / `with_extension` / case-key churn moved out of the
/// loop (envfix3: a warm unique-name miss over a 69-entry PATH spent ~310 us
/// re-deriving the same ~8 strings 69 times).
#[cfg(not(unix))]
struct ListedCandidate {
    listing_key: String,
    fold_key: String,
    file: PathBuf,
}

#[cfg(not(unix))]
fn listed_candidates(name: &str, extensions: &[String]) -> Vec<ListedCandidate> {
    let base = Path::new(name);
    let dotted = base.extension().is_some();
    let mut probes = Vec::with_capacity(extensions.len() + 1);
    let mut push = |candidate: &Path| {
        // file_name() is None for `.`/`..`-shaped candidates; the stat walk
        // could never match those against a listing either.
        if let Some(file_name) = candidate.file_name() {
            let listing_key = file_name.to_string_lossy().into_owned();
            let fold_key = listing_key.to_ascii_lowercase();
            probes.push(ListedCandidate {
                listing_key,
                fold_key,
                file: candidate.to_path_buf(),
            });
        }
    };
    if dotted {
        push(base);
    }
    for ext in extensions {
        push(&base.with_extension(ext));
    }
    if !dotted {
        push(base);
    }
    probes
}

/// The per-fingerprint PATH-scan scaffold (rubash#159): the split and
/// translated PATH directories plus the parsed PATHEXT order, built on the
/// first use after a fingerprint change and remembered for its life.
/// `cache` must be the locked lookup cache; a fingerprint mismatch resets
/// it first, same as the walk's own entry check.
#[cfg(not(unix))]
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
fn path_scan_scaffold<S: BuildHasher>(
    cache: &mut CommandLookupCache,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> (Arc<Vec<PathBuf>>, Arc<Vec<String>>, Arc<Vec<bool>>) {
    if cache.fingerprint != fingerprint {
        cache.reset(fingerprint.to_string());
    }
    let (dirs, dot_elements) = match (cache.path_dirs.as_ref(), cache.path_dot_elements.as_ref()) {
        (Some(dirs), Some(dot_elements)) => (Arc::clone(dirs), Arc::clone(dot_elements)),
        _ => {
            let mut dot_elements = Vec::new();
            let dirs =
                split_shell_path(env_vars.get("PATH").map(String::as_str).unwrap_or_default())
                    .into_iter()
                    .map(|dir| {
                        // rubash#3826: GNU findcmd.c:544 — expand a `~`-leading
                        // PATH element at lookup time (unless POSIX mode).
                        let dir = expand_path_element_tilde(&dir, env_vars);
                        // findcmd.c:550-551 is keyed on the element SPELLING
                        // beginning with `.`, read before the element is joined
                        // and anchored (rubash#3551).
                        dot_elements.push(dir.starts_with('.'));
                        // rubash#3104: fold a raw-byte pair in the element
                        // before the listing scan, like the unix walk; on
                        // Windows the folded string is already the WTF-8
                        // path spelling, so no byte conversion applies.
                        let folded =
                            crate::executor::substitution_metadata::fold_literal_char_escapes(&dir);
                        anchor_at_session_cwd(shell_path_to_windows(&folded, env_vars), env_vars)
                    })
                    .collect::<Vec<_>>();
            let dirs = Arc::new(dirs);
            let dot_elements = Arc::new(dot_elements);
            cache.path_dirs = Some(Arc::clone(&dirs));
            cache.path_dot_elements = Some(Arc::clone(&dot_elements));
            (dirs, dot_elements)
        }
    };
    let extensions = match cache.path_extensions.as_ref() {
        Some(extensions) => Arc::clone(extensions),
        None => {
            let extensions = Arc::new(executable_extensions(env_vars));
            cache.path_extensions = Some(Arc::clone(&extensions));
            extensions
        }
    };
    (dirs, extensions, dot_elements)
}

/// Merged Windows PATH scan (rubash#159). Mirrors the walk shape of GNU
/// findcmd.c:623 find_user_command_in_path (first match wins, PATH order
/// preserved, per-directory extension order from executable_candidate),
/// but consults the per-fingerprint scan scaffold and the cached
/// directory listings under one lock. A hit is answered from the listing
/// alone (plus the is_file confirm); a miss is never concluded from the
/// listing — it is confirmed by direct candidate probes (rubash#392), so
/// the only cost a warm lookup pays is the listing check itself.
#[cfg(not(unix))]
pub(super) fn find_in_path_via_listings<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> Option<PathBuf> {
    // findcmd.c:632 resets dot_found_in_search at walk entry;
    // findcmd.c:550-551 then sets it whenever an element beginning with
    // `.` resolves to the session cwd — including the element the hit
    // lands in. The verdict rides the session's dot_found side channel
    // for the next phash_insert (rubash#3551, Windows listing face).
    let mut dot_found = false;
    let result = find_in_path_via_listings_inner(name, env_vars, fingerprint, &mut dot_found);
    set_dot_found_in_search(env_vars, dot_found);
    result
}

#[cfg(not(unix))]
fn find_in_path_via_listings_inner<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
    dot_found: &mut bool,
) -> Option<PathBuf> {
    let scope = session_scope(env_vars);
    let mut stores = command_lookup_stores();
    let cache = session_lookup_slice(&mut stores, &scope);
    let (dirs, extensions, dot_elements) = path_scan_scaffold(cache, env_vars, fingerprint);
    // Candidate spellings are per-NAME, not per-directory (GNU passes the
    // same NAME through the whole walk); derive them once so a miss costs
    // one contains() per PATH entry per PATHEXT candidate and no
    // allocation at all.
    let candidates = listed_candidates(name, &extensions);
    for attempt in 0..2 {
        for (index, dir) in dirs.iter().enumerate() {
            // findcmd.c:550-551: a `.`-spelled element that resolves to
            // the session cwd sets dot_found_in_search, examined in PATH
            // order before the hit test below (rubash#3551).
            if !*dot_found && dot_elements[index] && path_element_is_session_cwd(dir, env_vars) {
                *dot_found = true;
            }
            let listing = cached_dir_listing(cache, dir);
            for candidate in &candidates {
                // rubash#799 relaxed by rubash#1283: within one directory a
                // byte-equal listing hit (arm above) wins; this fold arm
                // admits the volume's ASCII case-folding on BOTH the stem
                // (System32 ships PING.EXE/NETSTAT.EXE/TRACERT.EXE — a
                // lowercase `ping` must reach them) and the appended
                // extension. The exact set answers with the candidate's own
                // spelling, so a same-directory `ping.exe` still beats a
                // `PING.EXE` fold. Extensionless candidates carry no
                // extension for the OS to fold, so they never enter the
                // fold arm — that arm must not become a whole-name fold
                // past the stem (`dir/foo bar` never matches `foo`).
                if listing.exact.contains(candidate.listing_key.as_str()) {
                    // The listing only proves the NAME exists; confirm the stat
                    // walk's exact semantics for directories and dangling symlinks.
                    let path = dir.join(&candidate.file);
                    if path.is_file() {
                        return Some(path);
                    }
                    continue;
                }
                if candidate.file.extension().is_some() {
                    if let Some(disk) = listing.fold.get(candidate.fold_key.as_str()) {
                        if listing_stem_ci_extension_ci(disk, &candidate.file) {
                            let path = dir.join(disk);
                            if path.is_file() {
                                return Some(path);
                            }
                        }
                    }
                }
            }
        }
        // rubash#392: before concluding a miss, stat every candidate name
        // directly — a probe hit means that directory's listing is stale,
        // so re-read it and re-walk once against fresh listings. The wpm
        // unlink+create window (WinuxCmd#1188/#1206) is exactly "the file
        // appeared inside an already-listed directory", and no Windows
        // timestamp oracle can prove a directory's entry set did not move
        // (directory mtime has coarse granularity and lazy flushes — the
        // mtime-stamp version of this check kept answering "absent" for a
        // file created inside the same timestamp tick). The probes are
        // GNU's own miss semantics: findcmd.c:623-697
        // find_user_command_in_path -> find_in_path_element -> file_status
        // (findcmd.c:113) stats NAME under each PATH element on every
        // unhashed lookup, so the negative answer always comes from the
        // filesystem, never from a cache. Hits return from the listing
        // scan above and never pay the probe grid.
        if attempt == 0 && confirm_listing_miss(cache, &dirs, &candidates).moved {
            continue;
        }
        break;
    }
    None
}

/// The fold arm's match predicate (rubash#799, stem relaxed by rubash#1283):
/// the on-disk name `disk` matches the candidate when the STEM compares
/// ASCII-case-insensitively (the Windows namespace folds case: System32
/// ships `PING.EXE` / `NETSTAT.EXE` / `TRACERT.EXE` / `HOSTNAME.EXE`, and a
/// lowercase invocation must reach them) and the appended EXTENSION differs
/// by ASCII case at most (`R` still runs an on-disk `R.EXE`). Byte-equal
/// candidates never reach this arm — the exact arm above already answered.
/// `candidate` must carry an extension — the caller gates that.
#[cfg(not(unix))]
fn listing_stem_ci_extension_ci(disk: &str, candidate: &Path) -> bool {
    let Some(stem) = candidate.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(ext) = candidate.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let Some(rest) = strip_prefix_ascii_ci(disk, stem) else {
        return false;
    };
    match rest.strip_prefix('.') {
        Some(disk_ext) => disk_ext.eq_ignore_ascii_case(ext),
        None => false,
    }
}

/// ASCII-case-insensitive prefix strip. `get` keeps multi-byte boundaries
/// safe: a prefix length that would slice mid-char yields `None` and the
/// fold simply misses (non-ASCII names never fold — #799's domain is the
/// ASCII command namespace).
#[cfg(not(unix))]
fn strip_prefix_ascii_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

/// What the rubash#392 probe grid learned about a would-be miss.
#[cfg(not(unix))]
struct MissProbe {
    /// At least one candidate spelling stat'ed present under a consulted
    /// PATH dir — the filesystem holds a file the listings claim absent.
    /// Unlike `moved`, this stays true on every later probe of the same
    /// name while the file exists, so it is the staleness oracle for a
    /// memoized miss (rubash#1723).
    hit: bool,
    /// At least one probed dir's re-read listing differed from the cached
    /// listing (and the fresh one was swapped in) — the listing scan's
    /// signal to re-walk exactly once.
    moved: bool,
}

/// Ground-truth confirmation for a would-be miss (rubash#392): stat each
/// candidate spelling under every consulted directory — the same probes
/// GNU's find_in_path_element -> file_status walk performs — and re-read
/// the listing of any directory where a probe hits. The probe is only a
/// staleness signal, never a match: the filesystem folds case behind the
/// command name's back (`dir/r.exe` stats true for on-disk `R.exe`), so the
/// rescan re-applies the listing contract (rubash#799 case policy as
/// relaxed by #1283) on the fresh
/// listing. A probe hit on a listing that turns out identical costs the
/// re-read but no rescan (the stale-miss name stays stale until the
/// listing moves). When a
/// listing actually moved, the dispatcher-probe outcomes ride the same
/// directories — a `wpm` install that adds a link can also flip a
/// `winuxcmd help NAME` answer — so they are cleared with it. Cost: PATH
/// entries x PATHEXT candidates stats, miss path only; hits never reach
/// this.
#[cfg(not(unix))]
fn confirm_listing_miss(
    cache: &mut CommandLookupCache,
    dirs: &[PathBuf],
    candidates: &[ListedCandidate],
) -> MissProbe {
    let mut probe = MissProbe {
        hit: false,
        moved: false,
    };
    for dir in dirs {
        if candidates
            .iter()
            .any(|candidate| dir.join(&candidate.file).is_file())
        {
            probe.hit = true;
            let fresh = read_dir_listing(dir);
            // `fold` is derived from `exact` but its per-key winner follows
            // enumeration order, so compare both — a case-distinct rename
            // on a case-sensitive directory can move `fold` while `exact`
            // stands.
            let moved = match cache.listings.get(dir) {
                Some(cached) => cached.exact != fresh.exact || cached.fold != fresh.fold,
                None => true,
            };
            if moved {
                probe.moved = true;
                cache.listings.insert(dir.clone(), Arc::new(fresh));
            }
        }
    }
    if probe.moved {
        cache.probes.clear();
    }
    probe
}

/// The memoized-miss gate (rubash#1723): GNU keeps no negative command
/// cache — findcmd.c:348-380 search_for_command re-stats even positively
/// hashed entries on every lookup, and findcmd.c:623-697
/// find_user_command_in_path re-walks $PATH for every unhashed name — so
/// a remembered miss may be served only after the filesystem re-confirms
/// the absence. Runs the rubash#392 probe grid (every candidate spelling
/// stat'ed under every PATH dir); a hit means the command appeared
/// mid-session (the `wpm` unlink+create window) and the memo is stale.
/// Bounded cost per repeated miss: one stat grid, no directory re-reads
/// unless a probe lands.
#[cfg(not(unix))]
pub(super) fn memoized_miss_still_absent<S: BuildHasher>(
    cache: &mut CommandLookupCache,
    name: &str,
    env_vars: &HashMap<String, String, S>,
    fingerprint: &str,
) -> bool {
    let (dirs, extensions, _dot_elements) = path_scan_scaffold(cache, env_vars, fingerprint);
    let candidates = listed_candidates(name, &extensions);
    !confirm_listing_miss(cache, &dirs, &candidates).hit
}

/// Unix arm of the memoized-miss gate: there is no listing cache to
/// revalidate, so the probe is GNU's own per-element existence check —
/// `dir.join(name)` stat'ed under every PATH element, the same walk
/// findcmd.c:623-697 performs (the real lookup then applies the
/// executable/directory tiers on a hit).
#[cfg(unix)]
pub(super) fn memoized_miss_still_absent<S: BuildHasher>(
    _cache: &mut CommandLookupCache,
    name: &str,
    env_vars: &HashMap<String, String, S>,
    _fingerprint: &str,
) -> bool {
    // rubash#3826: the probe must expand a `~`-leading element exactly
    // like the walk does, or a memoized miss would be served for a
    // command that is findable via the expanded element.
    !split_shell_path(env_vars.get("PATH").map(String::as_str).unwrap_or_default())
        .iter()
        .any(|dir| {
            let dir = expand_path_element_tilde(dir, env_vars);
            shell_path_to_windows(&dir, env_vars).join(name).is_file()
        })
}
