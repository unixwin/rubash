use super::*;

impl Executor {
    /// rubash#2612: what a `{var}` dup entry's source resolves to
    /// against the walk space at the entry's position (see
    /// FdWalkBinding): copy from this table slot, replay this stored
    /// entry as a `{var}` entry to materialize the copy, or fail the
    /// copy the way a closed source fails it.
    pub(in crate::executor) fn fd_walk_dup_action(
        &self,
        walk: &FdWalkSpace,
        source_fd: u32,
    ) -> FdWalkDupAction {
        match walk.get(&source_fd) {
            Some(FdWalkBinding::Closed) | Some(FdWalkBinding::Unmodelled) => {
                FdWalkDupAction::FailClosed
            }
            Some(FdWalkBinding::File(replay)) => FdWalkDupAction::Replay((**replay).clone()),
            Some(FdWalkBinding::TableSlot(slot)) => FdWalkDupAction::CopyFrom(*slot),
            None => FdWalkDupAction::CopyFrom(source_fd),
        }
    }

    /// rubash#2612: the binding a descriptor holds at the current
    /// walk position when an entry copies it: the walk's own record
    /// if the list has touched the descriptor, the ambient table's
    /// binding (as a TableSlot) if it has not, and Unmodelled when
    /// the descriptor is open in neither space (a dup of it fails
    /// in GNU's walk too, redir.c do_redirection_internal's dup arm
    /// on a closed redir_fd).
    pub(in crate::executor) fn fd_walk_resolve(
        &self,
        walk: &FdWalkSpace,
        fd: u32,
    ) -> FdWalkBinding {
        if let Some(binding) = walk.get(&fd) {
            return binding.clone();
        }
        if self.fd_table.is_open(fd) {
            FdWalkBinding::TableSlot(fd)
        } else {
            FdWalkBinding::Unmodelled
        }
    }

    /// rubash#2612: record one FIXED (non-`{var}`) entry's effect on
    /// the walk space as the ordered walk passes it — the recording
    /// half of do_redirections' single pass (redir.c:237), shared
    /// by every applier loop so the loops cannot drift. The entry
    /// itself is NOT applied here: its owners (routing layers,
    /// compound binders, delivery) apply it as before. What is
    /// recorded is exactly the binding a `{var}` entry of the same
    /// kind and target would have produced at this position.
    pub(in crate::executor) fn fd_walk_record_fixed_entry(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
    ) {
        let effective_fd = redirect
            .fd
            .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
        // Injected group redirects are the enclosing compound's
        // bindings, already materialized in the persistent table by
        // the compound's scoped bind before any body command runs:
        // they resolve through the table, never through a replay
        // (a replay would open the compound's file a second time).
        if crate::executor::support_names::is_injected_group_redirect(redirect) {
            walk.insert(effective_fd, FdWalkBinding::TableSlot(effective_fd));
            return;
        }
        match redirect.kind {
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                walk.insert(effective_fd, FdWalkBinding::Closed);
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                let target = self.expand_redirect_target(redirect);
                match redirect_target_fd_and_move(&target) {
                    Some((source_fd, move_source)) => {
                        let binding = self.fd_walk_resolve(walk, source_fd);
                        walk.insert(effective_fd, binding);
                        if move_source {
                            walk.insert(source_fd, FdWalkBinding::Closed);
                        }
                    }
                    // A dup kind whose target is not a dup spelling
                    // binds nothing a `{var}` entry could copy (the
                    // `{var}` dup arm itself declines it identically).
                    None => {
                        walk.insert(effective_fd, FdWalkBinding::Unmodelled);
                    }
                }
            }
            crate::parser::RedirectKind::Input => {
                // An fd-alias target (/dev/fd/N and kin) is serviced
                // by an open over the alias layer, which hands back
                // the aliased descriptor's own binding (the `{var}`
                // Input arm's established treatment) — so the walk
                // records the aliased slot's at-position binding,
                // not a file replay.
                let target = self.expand_redirect_target(redirect);
                if let Some(alias_fd) = crate::special_paths::fd_alias_target(&target) {
                    let binding = self.fd_walk_resolve(walk, alias_fd);
                    walk.insert(effective_fd, binding);
                } else {
                    walk.insert(
                        effective_fd,
                        FdWalkBinding::File(Box::new(redirect.clone())),
                    );
                }
            }
            crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ClobberOutput
            | crate::parser::RedirectKind::ReadWrite => {
                walk.insert(
                    effective_fd,
                    FdWalkBinding::File(Box::new(redirect.clone())),
                );
            }
            crate::parser::RedirectKind::CombinedOutput
            | crate::parser::RedirectKind::CombinedAppend => {
                // `>&word` / `&>word`: with a dup-spelling word the
                // redirector dups the source (r_err_and_out's numeric
                // form); with a file word it opens the file on the
                // redirector — recorded as the plain open replay for
                // the redirector's slot (the paired std slot the C
                // code also binds is not modelled; see the W20
                // report).
                let target = self.expand_redirect_target(redirect);
                if super::execution_misc::redirect_target_is_dup_spelling(&target) {
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        let binding = self.fd_walk_resolve(walk, source_fd);
                        walk.insert(effective_fd, binding);
                        if move_source {
                            walk.insert(source_fd, FdWalkBinding::Closed);
                        }
                        return;
                    }
                }
                let mut replay = redirect.clone();
                replay.kind = if redirect.kind == crate::parser::RedirectKind::CombinedOutput {
                    crate::parser::RedirectKind::Output
                } else {
                    crate::parser::RedirectKind::Append
                };
                walk.insert(effective_fd, FdWalkBinding::File(Box::new(replay)));
            }
            crate::parser::RedirectKind::HereDoc
            | crate::parser::RedirectKind::HereString
            | crate::parser::RedirectKind::Unknown => {
                walk.insert(effective_fd, FdWalkBinding::Unmodelled);
            }
        }
    }

    /// The lowest descriptor >= `base` that is free in the owning
    /// walk's descriptor space, under the same soft-limit ceiling the
    /// fd table's own allocator applies (see
    /// FdTable::allocate_dynamic_with_limit). A slot is taken when
    /// this walk has claimed it (`claimed`), or when the ambient table
    /// or the walk's bound slots (`occupied_slots`) hold it and the
    /// walk has not CLOSED it at this position: a close frees its
    /// descriptor for the walk's later allocations in GNU's single
    /// space (`exec 10>f` then `cmd 10>&- {v}>g` allocates v=10), even
    /// though the ambient table, which the funnel path never applies
    /// the fixed entries to, still holds it open.
    ///
    /// GNU asks the kernel (redir.c:940 F_DUPFD), which answers from
    /// the descriptor bitmap. The table keeps its occupied numbers as
    /// runs (FdEntries::occupied_through), so the search jumps a whole
    /// run at a time, stopping only at a number the walk closed.
    pub(in crate::executor) fn fd_walk_lowest_free(
        &self,
        base: u32,
        occupied_slots: &std::collections::HashSet<u32>,
        walk: &FdWalkSpace,
        claimed: &[u32],
    ) -> Option<u32> {
        let limit = self.open_files_limit();
        let closed = |fd: &u32| matches!(walk.get(fd), Some(FdWalkBinding::Closed));
        let mut candidate = base;
        loop {
            if limit.is_some_and(|limit| candidate >= limit) {
                return None;
            }
            let run = self.fd_table.entries.occupied_through(candidate);
            let taken = claimed.contains(&candidate)
                || ((run.is_some() || occupied_slots.contains(&candidate)) && !closed(&candidate));
            if !taken {
                return Some(candidate);
            }
            candidate = match run {
                // Every number up to the run's end is taken unless the
                // walk closed it.
                Some(last) if !closed(&candidate) => walk
                    .keys()
                    .copied()
                    .filter(|fd| *fd > candidate && *fd <= last && closed(fd))
                    .min()
                    .unwrap_or(last + 1),
                _ => candidate + 1,
            };
        }
    }

    /// rubash#2615: allocate a dynamic fd against the descriptor
    /// space the owning walk has evolved (see fd_walk_lowest_free):
    /// like allocate_dynamic_fd_avoiding, except a descriptor the
    /// walk has closed at this position is free even when the
    /// ambient table still holds it open.
    pub(in crate::executor) fn allocate_dynamic_fd_in_walk(
        &mut self,
        occupied_slots: &std::collections::HashSet<u32>,
        walk: &FdWalkSpace,
    ) -> Option<u32> {
        self.fd_walk_lowest_free(10, occupied_slots, walk, &[])
    }

    /// The diagnostic name GNU's redirection_error (redir.c:149-158)
    /// reports for the entry whose undo save failed: a dup names its
    /// SOURCE fd (`3: Too many open files`), a close names fd 0, any
    /// other entry names its expanded target. rubash#4043.
    pub(in crate::executor) fn undo_save_error_target_name(
        &self,
        redirect: &Redirect,
        target: &str,
    ) -> String {
        match redirect.kind {
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                if let Some((source_fd, _)) = redirect_target_fd_and_move(target) {
                    source_fd.to_string()
                } else {
                    target.strip_prefix('&').unwrap_or(target).to_string()
                }
            }
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                "0".to_string()
            }
            _ => target.to_string(),
        }
    }

    /// rubash#2615: the undo-save slots GNU's do_redirections walk
    /// registers for ONE fixed (non-`{var}`) entry at its walk
    /// position, in registration order, each paired with the
    /// descriptor whose binding the save copies. When a command's
    /// redirections rebind a descriptor that is open at the entry's
    /// position, bash first dups it out of the way — add_undo_redirect
    /// (redir.c:1296) with F_DUPFD to the lowest free slot >=
    /// SHELL_FD_BASE (redir.c:86); for the dup arms the search starts
    /// above the dup source when the source is itself >= SHELL_FD_BASE
    /// (fdbase = redir_fd, passed at redir.c:1163, applied at
    /// redir.c:1303) — and the save stays open for the rest of the
    /// walk and for the command's whole duration, so every later
    /// REDIR_VARASSIGN allocation must count it. The gates, per arm:
    /// file/heredoc opens save an open redirector from SHELL_FD_BASE
    /// (redir.c:972/1091); a dup entry saves its open redirector from
    /// the fdbase above, unless source == redirector (a self-dup
    /// registers nothing, redir.c:1153's `redir_fd != redirector`);
    /// a move entry whose redirector is open earns a SECOND save, of
    /// its source, from SHELL_FD_BASE (redir.c:1175); a close entry
    /// saves its open redirector from SHELL_FD_BASE (redir.c:1253).
    /// An entry whose redirector is closed at its position registers
    /// only a close-undo (add_undo_close_redirect) and occupies
    /// nothing. `{var}` entries never reach here — a varassign's own
    /// undo is the varredir_close close record, never a save.
    ///
    /// rubash#4043: returns `None` when GNU's add_undo_redirect
    /// (redir.c:1303-1315) exhausts every candidate slot — the walk
    /// then fails EMFILE (`redirection error: cannot duplicate fd: Too
    /// many open files`) instead of silently dropping the save.
    pub(in crate::executor) fn try_fd_walk_undo_save_slots(
        &self,
        walk: &FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Option<Vec<(u32, u32)>> {
        let effective_fd = redirect
            .fd
            .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
        if !matches!(
            self.fd_walk_resolve(walk, effective_fd),
            FdWalkBinding::TableSlot(_) | FdWalkBinding::File(_)
        ) {
            return Some(Vec::new());
        }
        // Slots this entry's own open and saves take, on top of the
        // walk's space.
        let mut claimed: Vec<u32> = Vec::new();
        let mut saves: Vec<(u32, u32)> = Vec::new();
        let mut claim = |base: u32, source: u32, claimed: &mut Vec<u32>| -> bool {
            // GNU redir.c:1303-1315 add_undo_redirect:
            // try fdbase+1 / SHELL_FD_BASE, then SHELL_FD_BASE (10), then 0.
            let slot = self
                .fd_walk_lowest_free(base, occupied_slots, walk, claimed)
                .or_else(|| {
                    (base > 10)
                        .then(|| self.fd_walk_lowest_free(10, occupied_slots, walk, claimed))
                        .flatten()
                })
                .or_else(|| {
                    (base > 0)
                        .then(|| self.fd_walk_lowest_free(0, occupied_slots, walk, claimed))
                        .flatten()
                });
            if let Some(slot) = slot {
                claimed.push(slot);
                saves.push((slot, source));
                true
            } else {
                false
            }
        };
        match redirect.kind {
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                if !claim(10, effective_fd, &mut claimed) {
                    return None;
                }
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                let target = self.expand_redirect_target(redirect);
                if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                    if source_fd != effective_fd {
                        let base = if source_fd >= 10 { source_fd + 1 } else { 10 };
                        if !claim(base, effective_fd, &mut claimed) {
                            return None;
                        }
                    }
                    if move_source && !claim(10, source_fd, &mut claimed) {
                        return None;
                    }
                }
            }
            crate::parser::RedirectKind::Input
            | crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ClobberOutput
            | crate::parser::RedirectKind::ReadWrite
            | crate::parser::RedirectKind::HereDoc
            | crate::parser::RedirectKind::HereString
            | crate::parser::RedirectKind::CombinedOutput
            | crate::parser::RedirectKind::CombinedAppend => {
                // GNU redir.c:950/1072 opens the target fd BEFORE
                // add_undo_redirect (redir.c:983/1101), so if a slot is
                // available for the open it is occupied when the save
                // dup runs.
                if let Some(open_slot) = self.fd_walk_lowest_free(0, occupied_slots, walk, &claimed)
                {
                    claimed.push(open_slot);
                }
                if !claim(10, effective_fd, &mut claimed) {
                    return None;
                }
            }
            crate::parser::RedirectKind::Unknown => {}
        }
        Some(saves)
    }

    /// rubash#3991: register one fixed entry's undo saves into the
    /// walk space itself, at the entry's position — GNU's saves are
    /// real descriptors in the walk's one descriptor space
    /// (add_undo_redirect, redir.c:1296), so a later entry of the
    /// same list can dup FROM a save slot (`echo W10 9>o1.txt
    /// 1>&10` after `exec 9>seed.txt` copies the save of fd 9 at
    /// slot 10 into fd 1). Before this registration the saves were
    /// computed (fd_walk_undo_save_slots) only as an occupied-slot
    /// set for `{var}` allocation, and no walk could resolve a
    /// descriptor at a save slot, so such a dup failed EBADF. The
    /// binding recorded at a save slot is the binding the save
    /// copies — the source's own at-position binding, resolved
    /// before the entry itself is recorded — in the walk space's
    /// own currency, exactly like a plain dup entry's record
    /// (fd_walk_record_fixed_entry). Returns the claimed
    /// (slot, source) pairs so callers keeping an occupancy ledger
    /// can fold the slots in.
    pub(in crate::executor) fn try_fd_walk_register_saves(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Option<Vec<(u32, u32)>> {
        let saves = self.try_fd_walk_undo_save_slots(walk, redirect, occupied_slots)?;
        for (slot, source) in &saves {
            let binding = self.fd_walk_resolve(walk, *source);
            walk.insert(*slot, binding);
        }
        Some(saves)
    }

    pub(in crate::executor) fn fd_walk_register_saves(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Vec<(u32, u32)> {
        self.try_fd_walk_register_saves(walk, redirect, occupied_slots)
            .unwrap_or_default()
    }

    /// rubash#3999: the descriptor space `cmd`'s own list evolves
    /// through position `before` — the walk in_list_save_open
    /// mirrors, factored out so the read builtin's serve and
    /// availability machinery resolves the same bindings (list
    /// entries AND the undo saves earlier entries earned through
    /// fd_walk_register_saves, the #3998 registry; GNU's saves are
    /// real descriptors in the one walk space, add_undo_redirect
    /// redir.c:1296). Slots the list never touched are absent:
    /// callers resolve those against the ambient fd table.
    fn in_list_walk_space(&self, cmd: &CommandNode, before: usize) -> FdWalkSpace {
        let mut walk = FdWalkSpace::new();
        let mut occupied_slots: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for redirect in cmd.redirects.iter().take(before) {
            if let Some(entry_fd) = redirect.fd {
                occupied_slots.insert(entry_fd);
            }
            if redirect.fd_var.is_none() {
                for (slot, _source) in
                    self.fd_walk_register_saves(&mut walk, redirect, &occupied_slots)
                {
                    occupied_slots.insert(slot);
                }
                self.fd_walk_record_fixed_entry(&mut walk, redirect);
            }
        }
        walk
    }

    /// rubash#3999: the binding `fd` holds at list position `before`
    /// in `cmd`'s own redirect list, in the walk's currency — a save
    /// slot an earlier entry earned, or a binding an earlier entry
    /// recorded. None when no entry before `before` touches fd: the
    /// ambient fd table then governs. Same undoable-walk gate as
    /// in_list_save_open — a subshell head or a pipeline element is
    /// the fork child's RX_ACTIVE pass and earns no saves.
    pub(in crate::executor) fn in_list_walk_binding(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> Option<FdWalkBinding> {
        if cmd.subshell_command.is_some() || cmd.pipe.is_some() || cmd.pipeline_command.is_some() {
            return None;
        }
        self.in_list_walk_space(cmd, before).get(&fd).cloned()
    }

    /// rubash#3991: whether `fd` names a live descriptor recorded
    /// in `cmd`'s walk at list position `before` — in particular an
    /// undo save earned by an entry before that position (see
    /// fd_walk_register_saves), which the fd table alone cannot
    /// see. Mirrors the walk over the prefix in the shared space;
    /// a slot the list itself rebound or closed after the save
    /// resolves to that later record, exactly like a plain
    /// descriptor. Undoable walks only: a subshell head or a
    /// pipeline element is the fork child's RX_ACTIVE pass and
    /// earns no saves.
    pub(in crate::executor) fn in_list_save_open(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> bool {
        if cmd.subshell_command.is_some() || cmd.pipe.is_some() || cmd.pipeline_command.is_some() {
            return false;
        }
        matches!(
            self.in_list_walk_space(cmd, before).get(&fd),
            Some(FdWalkBinding::TableSlot(_) | FdWalkBinding::File(_))
        )
    }
}
