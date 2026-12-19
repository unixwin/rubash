# Thread-spawn inventory (rubash#4211)

Baseline: current `master` audit for rubash#4211. This inventory covers
`thread::spawn` in `src/`; test-only spawns inside `#[cfg(test)]` modules are
listed separately because they are joined or bounded by the test harness and
are not embedded-host lifetime paths.

## Production spawns

| Site | Lifetime owner / exit condition | Classification |
| --- | --- | --- |
| `src/builtins/exec.rs` stdout/stderr capture readers | Handles are joined after the child wait on the normal path. On a fatal signal path they are deliberately not joined because the process is dying and a grandchild may hold the pipe. | owned; bounded |
| `src/debugger/dap/mod.rs` reader bridge | Ends when the DAP input reaches EOF or the channel is broken. This is debugger-server infrastructure, not a `Session` word/pipeline pump. | endpoint-bounded |
| `src/executor/command_substitution_values.rs` fast capture reader | Joined after the child is reaped on the normal path. Fatal-signal early return intentionally avoids waiting on grandchildren while the shell is dying. | owned; bounded |
| `src/executor/compound_exec/coproc.rs` stderr forwarder | Stored in `coproc_stderr_forwarders` and joined by coproc retirement. | owned; joined |
| `src/executor/compound_exec/coproc.rs` displaced-writer watcher (non-Unix) | Emulates GNU's child-held redirect save fd. It exits when the coproc process exits; keeping it beyond session close is semantically necessary when the coproc outlives the session. | child-lifetime emulation |
| `src/executor/compound_exec/coproc.rs` stdin-body writer | Writes a finite here-string/heredoc body; exits on completion or when the child/stdin pipe closes. It must be able to outlive session teardown for a coproc that outlives the session. | pipe/child bounded |
| `src/executor/dev_fd_operands.rs` procsub FIFO pump | Owned by `DevOperandMaterialization`; drop signals an `AtomicBool` cancellation token, the FIFO open poll and copy loop observe it, and the owner reclaims the thread when possible. | **owned + cancellable (fixed)** |
| `src/executor/dev_fd_operands.rs` finite fd payload writer | Writes a finite substitution payload; exits on completion or EPIPE when the child/fd endpoint closes. | pipe/child bounded |
| `src/executor/external_inner.rs` capture drain | Joined at the capture-consumption point. | owned; joined |
| `src/executor/external_setup.rs` output-procsub feed | Stored in `procsub_feed_handles`; finished handles are pruned and `drain_procsub_feeds` joins them at executor/image lifetime boundaries. | owned; joined |
| `src/executor/pipeline_exec.rs` pipe-drain family | `spawn_pipe_drain` returns its `JoinHandle`; callers store the handles in drain vectors/options and join them at pipeline completion. | owned; joined |
| `src/executor/pipeline_stages.rs` dup-carrier readers | Stored in `stage_dup_readers` and joined before routing the staged streams. | owned; joined |
| `src/executor/pipeline_stages.rs` stage stdin payload writer | Stored in `stdin_writer` and joined after the child wait, when the child's stdin pipe is closed. | owned; joined |
| `src/executor/pipeline_stages.rs` fd-0 dup carrier writer | Writes a finite payload into a pipe owned by the spawned stage; exits on completion or when the pipe closes. Joining it in the parent could deadlock if a grandchild legitimately inherits the pipe, so its lifetime follows the pipe. | pipe/child bounded |
| `src/executor/shell_options.rs` `/dev/zero` and random-device pump (Windows) | Ends when the returned reader `File` and all duplicates close, which makes the write fail. An open device fd intentionally keeps its pump alive. | endpoint bounded |
| `src/signals/delivery.rs` Unix wrapper relay | Installed once per process while the wrapper role is armed; process-lifetime signal relay, not a per-session pump. | process daemon |
| `src/winuxcmd_fifo.rs` FIFO connect helper | The caller owns the created pipe handle. Normal connect completion exits the helper; interruption closes the handle, which aborts the pending connect. | caller bounded/cancellable |

## Test-only spawns

`src/expand/braces.rs`, `src/locale.rs`, and `src/debugger/dap_tests/mod.rs`
contain test scaffolding spawns. They are either joined directly or bounded by
`mpsc::recv_timeout` in the test; they do not run in an embedded production
`Session`.

## Residual policy

Detached is not automatically a leak in this codebase: several threads stand
in for a POSIX child/pipe endpoint whose correctness requires it to outlive
the `Session` object. The leak class rubash#4211 targets is an *unowned*
helper whose useful lifetime has ended. The procsub FIFO pump was that class:
with no marker-aware consumer it could wait in the FIFO write-open forever.
It is now owned by its materialization record and has a cancellation channel.
EOF/close-bounded endpoint pumps and process-lifetime emulation threads remain
intentional and are catalogued above rather than hidden.
