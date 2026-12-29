# WinuxCmd lsof completion

WinuxCmd #2361 adds endpoint selection with `+E`. The `-E` switch displays
endpoint information without selecting the other end. Bash-completion
2.18 lists neither switch. Rubash already passes both arguments through
to external commands.

To enable these options in an interactive rubash session, load
bash-completion 2.18, load its lsof completion, then source the extension.
For example, run these commands from the rubash repository root with
the vendored suite.

```bash
suite=tests/fixtures/ecosuite/bash-completion/upstream
source "$suite/bash_completion"
source "$suite/completions-core/lsof.bash"
source scripts/completions/winuxcmd-lsof.bash
```

Type `lsof +` or `lsof -` and request completion. Existing argument
completion stays with bash-completion. Source the original lsof
completion again to remove the extension.

Run `rubash --norc scripts/test-winuxcmd-lsof.bash` from the repository
root to check both option lists, exact matches and argument contexts.
The test does not require a running Windows endpoint collector.
