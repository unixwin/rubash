use super::*;

impl BindRegistry {
    /// Remove any binding for `keyseq` (bind -r; GNU's unbind_keyseq,
    /// bind.def:395-421, succeeds silently when nothing is bound).
    /// The removal is recorded for every keymap whose default table
    /// binds the sequence, so defaults stay removed too (rubash#2337).
    /// Returns true when an entry was removed.
    #[cfg(test)]
    pub fn unbind_keyseq(&mut self, keyseq: &str) -> bool {
        // unbind_keyseq (bind.def:391) translates the argument with
        // rl_translate_keyseq before looking the slot up, so any
        // spelling removes the one byte-sequence slot (rubash#2606).
        let bytes = keyseq_identity(keyseq);
        let before = self.entries.len();
        // A keymap-valued binding is never removed by unbinding its
        // sequence: rl_unbind_keyseq at a keymap slot stores
        // _rl_null_function in the map's ANYOTHERKEY and leaves the
        // map itself bound (oracle: `bind -r '\C-t'` after
        // prefix-meta keeps every `"\C-t…"` submap row).
        self.entries.retain(|entry| {
            keyseq_identity(&entry.keyseq) != bytes || matches!(entry.kind, BindKind::Keymap { .. })
        });
        let removed = self.entries.len() != before;
        let mut changed = removed;
        // That same unbind nulls the fallback of every map this
        // sequence is a slot into, whichever prefix set it.
        let targets: Vec<String> = KEYMAP_TABLE_SELECTORS
            .iter()
            .filter_map(|selector| {
                self.slot_target(normalize_keymap_name(selector.unwrap()), keyseq)
            })
            .collect();
        for target in &targets {
            if self.clear_fallback(target) {
                changed = true;
            }
        }
        if changed {
            self.generation += 1;
        }
        for keymap in KEYMAP_TABLE_SELECTORS {
            if crate::builtins::bind::default_bindings_for_keymap(keymap)
                .iter()
                .any(|(seq, _)| keyseq_identity(seq) == bytes)
            {
                self.record_removal(keyseq, keymap);
            }
        }
        removed
    }

    /// Remove every binding for the named function (bind -u,
    /// bind.def:375-393 unbind_command → rl_unbind_function_in_map):
    /// the session entries go away AND the function's default
    /// sequences are recorded as removed in every keymap
    /// (rubash#2337 — GNU mutates the maps themselves).
    /// Returns how many session entries went away.
    #[cfg(test)]
    pub fn unbind_function(&mut self, name: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(
            |entry| !matches!(&entry.kind, BindKind::Function { name: bound } if bound == name),
        );
        let removed = before - self.entries.len();
        // A fallback holding the function is a binding of it too:
        // rl_unbind_function_in_map clears a map's ANYOTHERKEY slot
        // when it holds the function.
        let fallbacks_before = self.fallbacks.len();
        self.fallbacks.retain(
            |(_, kind)| !matches!(kind, BindKind::Function { name: bound } if bound == name),
        );
        if removed > 0 || self.fallbacks.len() != fallbacks_before {
            self.generation += 1;
        }
        for keymap in KEYMAP_TABLE_SELECTORS {
            for (seq, bound) in crate::builtins::bind::default_bindings_for_keymap(keymap) {
                if *bound == name {
                    self.record_removal(seq, keymap);
                }
            }
        }
        removed
    }

    /// `bind -u` scoped to one keymap: unbind_command removes the
    /// bindings in the CURRENT keymap only (bind.def:375-393). The
    /// session entries for the function in that keymap go away and the
    /// keymap's default sequences for the function are recorded as
    /// removed (rubash#2337).
    pub fn unbind_function_for_keymap(&mut self, name: &str, keymap: Option<&str>) {
        let wanted = self.resolve_keymap(keymap);
        self.entries.retain(|entry| {
            !(matches!(&entry.kind, BindKind::Function { name: bound } if bound == name)
                && normalize_keymap_name(entry.keymap.as_deref().unwrap_or("emacs-standard"))
                    == wanted)
        });
        // The keymap's own ANYOTHERKEY slot is one of its bindings
        // of the function (rl_unbind_function_in_map clears it).
        if matches!(self.keymap_fallback(&wanted), Some(BindKind::Function { name: bound }) if bound == name)
        {
            self.clear_fallback(&wanted);
            self.generation += 1;
        }
        for (seq, bound) in crate::builtins::bind::default_bindings_for_keymap(Some(&wanted)) {
            if *bound == name {
                self.record_removal(seq, Some(&wanted));
            }
        }
    }

    /// Bindings restricted to one keymap (`None` keymap counts as the
    /// current keymap, as in the C — rubash#2386). A stored entry with
    /// no keymap (constructible only outside [`BindRegistry::register`],
    /// which stamps one) keeps the legacy emacs-standard reading.
    pub fn entries_for_keymap<'a>(
        &'a self,
        keymap: Option<&'a str>,
    ) -> impl Iterator<Item = &'a BindEntry> + 'a {
        let wanted = self.resolve_keymap(keymap);
        self.entries
            .iter()
            .filter(move |entry| match entry.keymap.as_deref() {
                None => wanted == "emacs-standard",
                Some(bound) => normalize_keymap_name(bound) == wanted,
            })
    }

    /// Remove any binding for `keyseq` within one keymap (`None` =
    /// emacs-standard). GNU's `bind -r` unbinds in the current keymap
    /// only (bind.def:395-421 unbind_keyseq), so a vi-insert binding for
    /// the same sequence survives an emacs-standard removal. The
    /// removal is recorded even when no session entry existed — the
    /// sequence may be a DEFAULT binding, and GNU deletes those too
    /// (rubash#2337). Returns true when an entry went away.
    pub fn unbind_keyseq_for_keymap(&mut self, keyseq: &str, keymap: Option<&str>) -> bool {
        // Same translation-first rule as unbind_keyseq (bind.def:391;
        // rubash#2606): the argument's spelling does not matter,
        // only its byte sequence.
        let bytes = keyseq_identity(keyseq);
        let wanted = self.resolve_keymap(keymap);
        let before = self.entries.len();
        self.entries.retain(|entry| {
            if keyseq_identity(&entry.keyseq) != bytes
                || matches!(entry.kind, BindKind::Keymap { .. })
            {
                return true;
            }
            let bound = normalize_keymap_name(entry.keymap.as_deref().unwrap_or("emacs-standard"));
            bound != wanted
        });
        let removed = self.entries.len() != before;
        let mut changed = removed;
        // Unbinding at a keymap-valued slot in this map nulls the
        // target map's ANYOTHERKEY fallback; the map stays bound
        // (see unbind_keyseq).
        if let Some(target) = self.slot_target(&wanted, keyseq) {
            if self.clear_fallback(&target) {
                changed = true;
            }
        }
        if changed {
            self.generation += 1;
        }
        self.record_removal(keyseq, Some(&wanted));
        removed
    }

    /// The key sequences that invoke `function` in one keymap, in
    /// readline's listing order — GNU's rl_invoking_keyseqs_in_map over
    /// the effective map (bind.def query_bindings and
    /// rl_print_keybinding consume exactly this). The effective map is
    /// the keymap's default table (see
    /// [`crate::builtins::bind::default_bindings_for_keymap`]) with
    /// session registrations applied: a registered sequence shadows the
    /// default binding of the same sequence (rl_generic_bind replaces
    /// the slot, whatever kind the new binding is), and the session's
    /// own function bindings join the list. Keymap-valued slots
    /// (the defaults ESC→emacs-meta and C-x→emacs-ctlx, plus session
    /// prefix-meta bindings) are expanded recursively: the target
    /// map's rows compose under the slot's prefix, and the target's
    /// ANYOTHERKEY fallback lists at the bare prefix. The merged list
    /// is sorted in the C scan's order ([`keyseq_scan_order`]).
    /// The returned sequences are PRESENTATION strings: the dumpers
    /// and `bind -q` print readline's canonical rendering of the
    /// byte identity (_rl_get_keyname, bind.c:2580), never the
    /// spelling a sequence was registered under — a function bound
    /// via `"\M-z"` is reported invocable via `"\ez"`, and one bound
    /// under a raw-byte spelling via its `\C-x` form (rubash#2606).
    /// Storage keeps the written forms; only this listing face (and
    /// [`BindRegistry::snapshot`], [`BindRegistry::macro_bindings`])
    /// renders canonical, exactly like the C dumpers.
    pub fn invoking_keyseqs(&self, function: &str, keymap: Option<&str>) -> Vec<String> {
        let wanted = self.resolve_keymap(keymap);
        let mut path = vec![wanted.clone()];
        let mut seqs: Vec<String> = self
            .invoking_in(function, &wanted, &mut path)
            .iter()
            .map(|seq| canonical_keyseq(seq))
            .collect();
        seqs.sort_by(|a, b| keyseq_scan_order(a, b));
        seqs.dedup();
        seqs
    }

    /// The recursive half of [`BindRegistry::invoking_keyseqs`].
    /// `path` is the chain of keymaps whose slots led here; a slot
    /// whose target is already on the path is not expanded again —
    /// readline's own invoking scan recurses without a guard and
    /// crashes on a self-referential keymap (oracle: GNU 5.3.20
    /// segfaults on `bind -m emacs-meta 'Control-t: prefix-meta'`
    /// followed by `bind -m emacs-meta -q transpose-words`), so the
    /// finite answer here is a deliberate divergence from a crash.
    fn invoking_in(&self, function: &str, map: &str, path: &mut Vec<String>) -> Vec<String> {
        let slots = self.keymap_slots(map);
        let shadowed = |seq: &str| {
            self.is_removed(seq, Some(map))
                || self.entries.iter().any(|entry| {
                    keyseq_identity(&entry.keyseq) == keyseq_identity(seq)
                        && normalize_keymap_name(
                            entry.keymap.as_deref().unwrap_or("emacs-standard"),
                        ) == map
                })
        };
        // Direct rows of this map: the default table's rows that do
        // not live under a keymap-valued slot's prefix (those belong
        // to the target map and are composed back by the slot
        // recursion below — for emacs-standard the decomposition is
        // exact: the flattened table is the direct rows plus the
        // meta rows under \e and the ctlx rows under \C-x), minus
        // removals and session-shadowed sequences. All comparisons
        // are byte-identity ones (rubash#2606, see shadowed and
        // is_removed); the rows themselves keep the tables'
        // spellings, which are GNU's dump spellings.
        let mut seqs: Vec<String> = crate::builtins::bind::default_bindings_for_keymap(Some(map))
            .iter()
            .filter(|(_, bound)| *bound == function)
            .map(|(seq, _)| seq.to_string())
            .filter(|seq| {
                !slots
                    .iter()
                    .any(|(prefix, _)| seq.starts_with(prefix.as_str()))
                    && !shadowed(seq)
            })
            .collect();
        for entry in self.entries_for_keymap(Some(map)) {
            if let BindKind::Function { name } = &entry.kind {
                if name == function {
                    seqs.push(entry.keyseq.clone());
                }
            }
        }
        for (prefix, target) in &slots {
            if path.contains(target) {
                continue;
            }
            // The target's ANYOTHERKEY fallback lists at the bare
            // prefix (rl_invoking_keyseqs_in_map reports it there).
            if let Some(BindKind::Function { name }) = self.keymap_fallback(target) {
                if name == function {
                    seqs.push(prefix.clone());
                }
            }
            path.push(target.clone());
            for sub in self.invoking_in(function, target, path) {
                let composed = format!("{prefix}{sub}");
                // A sequence registered at the composed spelling in
                // THIS map wins over the row shining through the
                // slot (the recursive call already applied the
                // target map's own removals and shadows).
                if !shadowed(&composed) {
                    seqs.push(composed);
                }
            }
            path.pop();
        }
        seqs
    }

    /// Every macro visible in one keymap, as (sequence, text) pairs
    /// in readline's scan order — rl_macro_dumper (lib/readline/
    /// bind.c:2899) recurses keymaps exactly like the function
    /// dumper: a macro bound in a target map lists under each of
    /// this map's keymap-valued slots, and a target map's macro
    /// fallback lists at the bare prefix. The sequences are the
    /// dumper's canonical renderings of the byte identity, like
    /// [`BindRegistry::invoking_keyseqs`] — storage keeps the
    /// written forms (rubash#2606).
    pub fn macro_bindings(&self, keymap: Option<&str>) -> Vec<(String, String)> {
        let wanted = self.resolve_keymap(keymap);
        let mut path = vec![wanted.clone()];
        let mut macros: Vec<(String, String)> = self
            .macros_in(&wanted, &mut path)
            .into_iter()
            .map(|(seq, text)| (canonical_keyseq(&seq), text))
            .collect();
        macros.sort_by(|a, b| keyseq_scan_order(&a.0, &b.0));
        macros.dedup();
        macros
    }

    /// The recursive half of [`BindRegistry::macro_bindings`]; the
    /// visited-path rule is [`BindRegistry::invoking_in`]'s.
    fn macros_in(&self, map: &str, path: &mut Vec<String>) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for entry in self.entries_for_keymap(Some(map)) {
            if let BindKind::Macro { text } = &entry.kind {
                out.push((entry.keyseq.clone(), text.clone()));
            }
        }
        for (prefix, target) in self.keymap_slots(map) {
            if path.contains(&target) {
                continue;
            }
            if let Some(BindKind::Macro { text }) = self.keymap_fallback(&target) {
                out.push((prefix.clone(), text.clone()));
            }
            path.push(target.clone());
            for (sub, text) in self.macros_in(&target, path) {
                out.push((format!("{prefix}{sub}"), text));
            }
            path.pop();
        }
        out
    }

    pub fn snapshot(&self) -> Vec<BindEntry> {
        // The snapshot is the face `bind -X` prints from
        // (Executor::bind_registry_snapshot → the list_execute path)
        // and hosts mirror from. GNU's command map has no
        // registration order to preserve: print_unix_command_map
        // (bashline.c:4729) dumps it through rl_macro_dumper
        // (lib/readline/bind.c:2899), whose slot scan IS
        // translated-byte order (rubash#3194). Present the Execute
        // entries in that scan order — derived from the same byte
        // identity as registration (rubash#2606) — by permuting
        // them among the positions Execute entries already occupy;
        // every other kind keeps its registry position, and
        // per-keymap filtering of the result stays sorted because
        // a subsequence of a sorted sequence is sorted. The
        // presented keyseqs are the canonical renderings of the
        // byte identity (the dumper prints bytes, never the
        // spelling that was typed); the registry's stored written
        // forms are untouched — this Vec is a presentation copy,
        // and the tier-A bind view does not come through here.
        let mut entries: Vec<BindEntry> = self
            .entries
            .iter()
            .map(|entry| {
                let mut presented = entry.clone();
                presented.keyseq = canonical_keyseq(&entry.keyseq);
                presented
            })
            .collect();
        let mut execute: Vec<BindEntry> = entries
            .iter()
            .filter(|entry| matches!(entry.kind, BindKind::Execute { .. }))
            .cloned()
            .collect();
        execute.sort_by(|a, b| keyseq_scan_order(&a.keyseq, &b.keyseq));
        let mut execute = execute.into_iter();
        for entry in entries.iter_mut() {
            if matches!(entry.kind, BindKind::Execute { .. }) {
                if let Some(sorted) = execute.next() {
                    *entry = sorted;
                }
            }
        }
        entries
    }
}
