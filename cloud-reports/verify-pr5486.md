# Independent verification of rubash PR #5486

**Verdict — FAIL. The classifier adds both system directories to a relative WinuxCmd applet under `env -i` in the diagnostic build.**

[PR #5486](https://github.com/unixwin/rubash/pull/5486) is a Windows behavior fix. [Issue #5189](https://github.com/unixwin/rubash/issues/5189) describes native programs failing without system directories. Current main already has defaults for ordinary native programs. This PR addresses which children qualify after interpreter selection. Timing comparisons and moved-line accounting do not apply to this change.

The decisive pair is **L10 vs A01**. I set `WINUXCMD_HOME` to the absolute tools directory and launched the same hardlink two ways. In the Linux diagnostic builds, main kept both environments empty. The PR added `SystemRoot` and `WINDIR` for `./tools/applet.exe` and kept the absolute path clean. The relative path fails the installation prefix check before the classifier can inspect the hardlink. This contradicts the PR's explicit applet guarantee. The bridge and native shebang fixes worked in the same builds.

**Native Windows behavior is UNVERIFIED.** The diagnostic uses Linux processes and substitutes for Windows directory lookup and file identity. The unmodified Linux binaries agreed byte for byte on all 44 scripts. All Linux tests in the touched files passed or were explicitly ignored. The broader integration results and pre-existing build warnings are reported separately below.

## Revisions and scope

I read the PR description and the complete merge-base diff before building. I used `git fetch origin pull/5486/head`, fetched `main` separately and checked both SHAs against `git ls-remote`. Both builds used clean detached worktrees. The report branch starts at the tested main commit and contains only verification artifacts.

| Role | Commit |
| --- | --- |
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `8019c98562edc5291a5975dd8d212704aa64998c` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |

Main had 39 commits beyond that base. I checked the five changed files against the base on main and found no differences. The PR diff adds 126 lines and removes 15. Unrelated changes elsewhere mean broad-suite differences require individual attribution. The declare repair #5483 (`4bb22ae23`) is an ancestor of both builds. I did not merge or rebase the PR.

The host was Debian 13 x86-64 Linux, kernel `6.18.64`, rustc `1.101.0 (4fe83d837 2026-12-22)`, Cargo `1.101.0 (6b5fa4792 2026-12-16)`. I built the default features with `cargo build --locked --bin rubash`, with debug info disabled for dev and test. The binaries reported build IDs `305f14c0d` and `8019c9856`. Their respective SHA-256 digests were `9d3fa6f5e5e72beeea756368ea1b510237a2750ce319947f5c2c1d54bd2faf6f` and `d43680b1316520f0cb8c01918c7f749f063ad769d391cf056eb15daddf7c528b`.

The independent scripts compare rubash revisions directly. Any system Bash control used by the repository tests, including #4332, is **UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**. I used no system shell as a semantic oracle.

## Why the behavior changes

- In the pinned GNU tree `9c465866b7d849378369ef700cbe2965aa9691e3`, `builtins/exec.def:202–210` in `exec_builtin` constructs an empty environment for `-c`. In `execute_cmd.c:6001–6043`, `execute_shell_script` selects the interpreter and passes the environment to `shell_execve`. Rubash supplies the two Windows defaults separately.
- Main tied startup defaults to path conversion. In `src/builtins/exec/spawn_and_options/process.rs:132–136`, `exec -c` consulted `external_child_uses_native_env(program, env_vars)` on the requested file. In `src/executor/external_inner/guards_diag/env_command.rs:83–135`, `env -i` consulted the same predicate using the composed child map. In `src/executor/path/windows_argv/arg_translate.rs:335–358`, scripts routed through the shell and, by default, namespace bridges and POSIX-aware programs all return false. That loses defaults for bridges and for a script whose actual interpreter is native.
- Head preserves the command and `used_shell` together at `process.rs:49–82`, clears the environment and checks the selected image at lines 132–142. For `env -i`, `src/executor/external_inner/mod.rs:213–254` builds the command, installs explicit assignments, then uses the shell's real variable table only to classify the image. The new predicate at `src/executor/path/clean_windows_env.rs:9–19` requires both `!used_shell` and `!posix_aware_child(Path::new(child.get_program()), shell_env)`.
- In `src/executor/path/command_spawn/shebang_and_winuxcmd.rs`, a shell wrapper returns true (lines 26–48), a foreign interpreter returns false (189–201), and the bridge list includes mosh (516–523). The dispatcher and a verified applet hardlink qualify as POSIX-aware (546–553 and 592–623). A copy in the same directory has a distinct file identity. The clean startup test is independent of the legacy argv switch.
- Bridge argv handling remains at `src/executor/path/command_spawn/mod.rs:300,361–363`. Environment value conversion still uses the original `program` and the composed map at `env_command.rs:83–129`, including separate PATH and TMPDIR handling. Thus using the shell map for identity does not export it or switch the conversion policy to the interpreter. Non-clean inheritance stays on the old path. Clean listing returns before spawn.
- `clean_windows_env.rs:24–67` calls `GetSystemWindowsDirectoryW`, falls back to a nonempty NUL-free session value per missing key, and skips any existing spelling case-insensitively, including an empty value. The new Windows unit test inspects a prepared command for bridges and a cmd.exe shebang. The helper test in the integration file checks five exports through a subprocess. The native PowerShell test exercises a direct image.

## Probe method

[probes.py](verify-pr5486/probes.py) writes each case as a separate LF script and invokes the selected binary with `--noprofile --norc`. The harness starts the parent shell with only `PATH=/usr/bin:/bin` and `LC_ALL=C`. The script exports visible values for SystemRoot and WINDIR, the five leak candidates APPDATA, USERPROFILE, HOME, ComSpec and BASH_ENV, another sentinel LEAK and a fixture WINUXCMD_HOME. BASH_ENV is set after startup. The ELF recorder prints its called basename and last operand (or `-`), then every received environment entry in byte-sorted order. The capture retains stdout and stderr separately as bytes and records the exit status. The bridge names are local fixtures. No network clients run.

The `.test` fixtures use absolute shebangs to the recorder, an applet hardlink or `/bin/dash`. The shell script prints only SystemRoot, WINDIR and LEAK. The program called `other.exe` is a separate copy of the dispatcher fixture. For the issue reproductions, N and P resolve to Linux Node v24.22.3 and Python 3.12.14, and q lists Node's sorted environment keys. Python opens an unconnected socket.

### Unmodified Linux binaries

All 44 pairs matched. The Linux kernel handles shebangs and the Windows defaults are compiled out. L01–L08 therefore do **not** reproduce a loader failure on this host. On both builds the children see no parent exports. L09 retains an empty mixed-case override and the last assignment. L20–L23 reproduce the command shapes from the issue, using Linux programs.

Each `b'...'` or `b"..."` is a Python byte literal. `\n` is LF, `\x00` is NUL, and `b''` is zero bytes. A shared column gives the recorded value for **each** revision. The two output streams were never merged.

| ID | Script after setup | Main stdout | Head stdout | Both stderr | Both status |
| --- | --- | --- | --- | --- | ---: |
| L01 | `exec -c ./ssh.exe /home/guest` | `b'ssh.exe /home/guest\n'` | `b'ssh.exe /home/guest\n'` | `b''` | 0 |
| L02 | `env -i REMOTE=/var/log/x ./ssh.exe /var/log/x` | `b'ssh.exe /var/log/x\nREMOTE=/var/log/x\n'` | `b'ssh.exe /var/log/x\nREMOTE=/var/log/x\n'` | `b''` | 0 |
| L03 | `exec -c ./scp.exe /tmp/x` | `b'scp.exe /tmp/x\n'` | `b'scp.exe /tmp/x\n'` | `b''` | 0 |
| L04 | `env -i ./sftp.exe /mnt/c/x` | `b'sftp.exe /mnt/c/x\n'` | `b'sftp.exe /mnt/c/x\n'` | `b''` | 0 |
| L05 | `exec -c ./wsl.exe /home/guest` | `b'wsl.exe /home/guest\n'` | `b'wsl.exe /home/guest\n'` | `b''` | 0 |
| L06 | `env -i ./wsl.exe /dev/null` | `b'wsl.exe /dev/null\n'` | `b'wsl.exe /dev/null\n'` | `b''` | 0 |
| L07 | `exec -c ./native.test exec` | `b'native.exe exec\n'` | `b'native.exe exec\n'` | `b''` | 0 |
| L08 | `env -i ./native.test env` | `b'native.exe env\n'` | `b'native.exe env\n'` | `b''` | 0 |
| L09 | `env -i -- WinDir= SystemRoot=first SystemRoot=last ./native.exe` | `b'native.exe -\nSystemRoot=last\nWinDir=\n'` | `b'native.exe -\nSystemRoot=last\nWinDir=\n'` | `b''` | 0 |
| L10 | `env -i ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| L11 | `exec -c ./tools/winuxcmd.exe` | `b'winuxcmd.exe -\n'` | `b'winuxcmd.exe -\n'` | `b''` | 0 |
| L12 | `unset SystemRoot WINDIR; env -i ./native.exe` | `b'native.exe -\n'` | `b'native.exe -\n'` | `b''` | 0 |
| L13 | `env -i ./shell.test` | `b'shell <><><>\n'` | `b'shell <><><>\n'` | `b''` | 0 |
| L14 | `exec -c ./shell.test` | `b'shell <><><>\n'` | `b'shell <><><>\n'` | `b''` | 0 |
| L15 | `env -i WINUXCMD_HOME=/other ./tools/applet.exe` | `b'applet.exe -\nWINUXCMD_HOME=/other\n'` | `b'applet.exe -\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |
| L16 | `env -i ./tools/other.exe` | `b'other.exe -\n'` | `b'other.exe -\n'` | `b''` | 0 |
| L17 | `env -i WinDir= ./ssh.exe` | `b'ssh.exe -\nWinDir=\n'` | `b'ssh.exe -\nWinDir=\n'` | `b''` | 0 |
| L18 | `env -i ./applet.test via-script` | `b'applet.exe via-script\n'` | `b'applet.exe via-script\n'` | `b''` | 0 |
| L19 | `exec -c ./native.exe` | `b'native.exe -\n'` | `b'native.exe -\n'` | `b''` | 0 |
| L20 | `exec -c "$N" -e "$q"` | `b'\n'` | `b'\n'` | `b''` | 0 |
| L21 | `env -i "$N" -e "$q"` | `b'\n'` | `b'\n'` | `b''` | 0 |
| L22 | `env -i "$P" -I -c 'import socket; socket.socket(); print("ok")'` | `b'ok\n'` | `b'ok\n'` | `b''` | 0 |
| L23 | `env -i SYSTEMROOT='C:\WINDOWS' "$N" -e "$q"` | `b'SYSTEMROOT\n'` | `b'SYSTEMROOT\n'` | `b''` | 0 |
| A01 | `env -i "$PWD/tools/applet.exe"` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A02 | `env -i WINUXCMD_HOME=/other "$PWD/tools/applet.exe"` | `b'applet.exe -\nWINUXCMD_HOME=/other\n'` | `b'applet.exe -\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |
| A03 | `unset WINUXCMD_HOME; env -i ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A04 | `env -i -C . ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A05 | `exec -c ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A06 | `unset WINUXCMD_HOME; export WINUXCMD="$PWD/tools/winuxcmd.exe"; env -i ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A07 | `env -i "$PWD/tools/other.exe"` | `b'other.exe -\n'` | `b'other.exe -\n'` | `b''` | 0 |
| A08 | `env -i tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| A09 | `export WINUXCMD_HOME=./tools; env -i ./tools/applet.exe` | `b'applet.exe -\n'` | `b'applet.exe -\n'` | `b''` | 0 |
| N01 | `env -i -0 B=two A=one B=last` | `b'B=last\x00A=one\x00'` | `b'B=last\x00A=one\x00'` | `b''` | 0 |
| N02 | `env -i -C / /usr/bin/pwd` | `b'/\n'` | `b'/\n'` | `b''` | 0 |
| N03 | `env -u HOME /usr/bin/printenv LEAK HOME` | `b'x\n'` | `b'x\n'` | `b''` | 1 |
| N04 | `exec -c -a renamed ./native.exe status` | `b'renamed status\n'` | `b'renamed status\n'` | `b'child diagnostic\n'` | 37 |
| N05 | `env -i ./no-such-command-5486` | `b''` | `b''` | `b"env: failed to run command './no-such-command-5486': No such file or directory\n"` | 127 |
| N06 | `env -i ./MoSh.ExE /var/log/x` | `b'MoSh.ExE /var/log/x\n'` | `b'MoSh.ExE /var/log/x\n'` | `b''` | 0 |
| N07 | `env -i ONE=1 ./native.exe 9>fd.out` | `b'native.exe -\nONE=1\n'` | `b'native.exe -\nONE=1\n'` | `b''` | 0 |
| N08 | `exec /usr/bin/printenv LEAK SystemRoot WINDIR` | `b'x\nparent\nparent\n'` | `b'x\nparent\nparent\n'` | `b''` | 0 |
| N09 | `env -i __RUBASH_ARGV_DIALECT=legacy ./tools/applet.exe` | `b'applet.exe -\n__RUBASH_ARGV_DIALECT=legacy\n'` | `b'applet.exe -\n__RUBASH_ARGV_DIALECT=legacy\n'` | `b''` | 0 |
| N10 | `export __RUBASH_ARGV_DIALECT=legacy; exec -c ./tools/winuxcmd.exe` | `b'winuxcmd.exe -\n'` | `b'winuxcmd.exe -\n'` | `b''` | 0 |
| N11 | `env -i WINUXCMD_HOME=/other ./tools/other.exe` | `b'other.exe -\nWINUXCMD_HOME=/other\n'` | `b'other.exe -\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |
| N12 | `env -i -0 ./native.exe` | `b''` | `b''` | `b'env: cannot specify --null (-0) with command\n'` | 125 |

The neighboring controls include N01 (NUL listing and replacement order), N02 (child working directory), N03 (selective unset), N04 (argv zero and independent stderr/status propagation), N05 (lookup failure), N07 (descriptor 9), N08 (non-clean inheritance) and N12 (invalid null-output combination). N03, N04, N05 and N12 deliberately exercise nonzero exits. None regressed.

### Diagnostic Linux builds with selected Windows decisions enabled

[diagnostic.py](verify-pr5486/diagnostic.py) extracts a disposable `git archive HEAD`, enables the actual clean-launch branches, image predicates and the Windows shebang decision for `.test` files, and rebuilds. It returns the fixed value `X:/OS` in place of the Windows directory query and substitutes device/inode identity for volume/file index. The script leaves the tracked source in both checkouts untouched. Linux still owns lookup, argv and value encoding, environment storage and process creation. These runs isolate the change in policy. They cannot establish Windows startup behavior or Windows path conversion.

I added A01–A09 on both revisions after seeing the L10 difference. The two diagnostic builds differed in 16 of 44 cases. All differences were in stdout. The table uses the scripts and byte notation above. **Every omitted row matched the unmodified Linux table exactly on both revisions**, including stderr and status. A separate pass with the Unix-only typed-name arm still active gave identical records for all 35 L and N cases on each revision.

- **Intended changes.** Main omitted both defaults for L01–L06 (bridge names) and L07–L08 (native shebang). Head added exactly the missing names. N06 did the same for mixed-case mosh. L17 added only SystemRoot, preserving the explicit empty WinDir. The legacy argv setting no longer causes the dispatcher in N10 to receive the defaults.
- **Controls.** L09 kept the user's keys. L12 and L19 already received both defaults on main. L11, L13, L14 and L18 stayed clean. In L08 and L18 the recorder shows a `.test` name because Unix `process.arg0` at `external_inner/mod.rs:229–233` sets the typed name after interpreter selection. The recorder itself ran.
- **Regression.** L10, A04, A06 and A08 newly received both defaults. L10 and A08 differ only by `./`. A04 adds `-C .`. A06 supplies an absolute dispatcher path instead of WINUXCMD_HOME. No other parent keys appeared.
- **Isolation.** A01 (absolute program), A03 (no configured root), A05 (`exec -c`) and A09 (matching relative root) each kept `b'applet.exe -\n'` on both builds. A02 repaired classification for an absolute program with a conflicting child assignment. The analogous relative L15 still received both defaults, as did N09 with the legacy child setting. L16, A07 and N11 correctly gave the separate copy both defaults.

| ID | Main stdout | Head stdout | Both stderr | Both status |
| --- | --- | --- | --- | ---: |
| L01 | `b'ssh.exe /home/guest\n'` | `b'ssh.exe /home/guest\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L02 | `b'ssh.exe /var/log/x\nREMOTE=/var/log/x\n'` | `b'ssh.exe /var/log/x\nREMOTE=/var/log/x\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L03 | `b'scp.exe /tmp/x\n'` | `b'scp.exe /tmp/x\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L04 | `b'sftp.exe /mnt/c/x\n'` | `b'sftp.exe /mnt/c/x\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L05 | `b'wsl.exe /home/guest\n'` | `b'wsl.exe /home/guest\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L06 | `b'wsl.exe /dev/null\n'` | `b'wsl.exe /dev/null\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L07 | `b'native.exe exec\n'` | `b'native.exe exec\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L08 | `b'native.test env\n'` | `b'native.test env\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L10 | `b'applet.exe -\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L12 | `b'native.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'native.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L15 | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\nWINUXCMD_HOME=/other\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |
| L16 | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L17 | `b'ssh.exe -\nWinDir=\n'` | `b'ssh.exe -\nSystemRoot=X:/OS\nWinDir=\n'` | `b''` | 0 |
| L18 | `b'applet.test via-script\n'` | `b'applet.test via-script\n'` | `b''` | 0 |
| L19 | `b'native.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'native.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| L20 | `b'SystemRoot,WINDIR\n'` | `b'SystemRoot,WINDIR\n'` | `b''` | 0 |
| L21 | `b'SystemRoot,WINDIR\n'` | `b'SystemRoot,WINDIR\n'` | `b''` | 0 |
| L23 | `b'SYSTEMROOT,WINDIR\n'` | `b'SYSTEMROOT,WINDIR\n'` | `b''` | 0 |
| A02 | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\nWINUXCMD_HOME=/other\n'` | `b'applet.exe -\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |
| A04 | `b'applet.exe -\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| A06 | `b'applet.exe -\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| A07 | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| A08 | `b'applet.exe -\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| N04 | `b'renamed status\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'renamed status\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'child diagnostic\n'` | 37 |
| N06 | `b'MoSh.ExE /var/log/x\n'` | `b'MoSh.ExE /var/log/x\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| N07 | `b'native.exe -\nONE=1\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'native.exe -\nONE=1\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b''` | 0 |
| N09 | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n__RUBASH_ARGV_DIALECT=legacy\n'` | `b'applet.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n__RUBASH_ARGV_DIALECT=legacy\n'` | `b''` | 0 |
| N10 | `b'winuxcmd.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\n'` | `b'winuxcmd.exe -\n'` | `b''` | 0 |
| N11 | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\nWINUXCMD_HOME=/other\n'` | `b'other.exe -\nSystemRoot=X:/OS\nWINDIR=X:/OS\nWINUXCMD_HOME=/other\n'` | `b''` | 0 |

### The relative applet path

The deciding case is `env -i ./tools/applet.exe` with the process and shell in the same directory, an **absolute** `WINUXCMD_HOME` pointing at `tools`, and an applet hardlinked to `tools/winuxcmd.exe`. Each probe starts a fresh shell. The diagnostic variant deliberately selects `Command::new(program)` for direct launches, as the Windows branch does at `src/executor/path/command_spawn/mod.rs:464–467`. The original Linux-only `exec_name` arm uses the word as typed for slash names. I tested both selections to isolate that difference.

1. A clean `env -i` composition has no PWD here. `src/executor/external_inner/mod.rs:93–100,163–172,489–490` constructs the lookup map from the child values, adding a default PATH for resolution. `materialize_required_windows_env` returns immediately on clean launches at `env_command.rs:135–142`. The PR supplies the shell's map for the identity check later at lines 246–253.
2. The slash-name branch at `src/executor/path/mod.rs:1403–1426` goes through `anchor_at_session_cwd` (523–537). With no absolute PWD in that map it retains the relative candidate. For this spelling on Windows, `shell_root_map/mod.rs:455–459,529–536` changes slash direction. `windows_argv/exec_probe.rs:346–362` returns an existing file as given. `spawn_exec_name` returns None on Windows (path/mod.rs:1802–1809).
3. Main classifies with the clean map. Without a configured home or dispatcher it can find the marker beside the relative file and check the hardlink. The flat installation root is the file's parent (`shell_root_map/roots_and_tools.rs:272–296`). Head instead compares that relative program against the shell's absolute installation root. `path_starts_with_ignore_case` compares path components literally after lowercasing. At `command_spawn/shebang_and_winuxcmd.rs:592–609` a configured root takes precedence and a prefix miss exits **before** marker fallback or the file identity test. The new predicate consequently treats the applet as native. This decision precedes the Win32 spawn.
4. The testable invariant is that naming the very same hardlink by an absolute or relative path should leave its clean environment unchanged. A fix should compare the image and installation root in the same path form before ruling out applet identity. Keep the separate-file control to avoid classifying every program under the directory as an applet.

[applet.rs](verify-pr5486/applet.rs) is a portable reproduction with a recorder that copies itself, creates the hardlink and launches four scripts through the supplied rubash. It needs no installed WinuxCmd. It compiled with warnings denied on Linux and type-checked for both MSVC targets. The unmodified Linux results were as follows.

| Child call | Main stdout | Head stdout | Both stderr | Both status |
| --- | --- | --- | --- | ---: |
| `env -i ./tools/applet.exe --child` | `b'SystemRoot=false WINDIR=false\n'` | `b'SystemRoot=false WINDIR=false\n'` | `b''` | 0 |
| `env -i "$1/applet.exe" --child` | `b'SystemRoot=false WINDIR=false\n'` | `b'SystemRoot=false WINDIR=false\n'` | `b''` | 0 |
| `env -i "$1/copy.exe" --child` | `b'SystemRoot=false WINDIR=false\n'` | `b'SystemRoot=false WINDIR=false\n'` | `b''` | 0 |
| `exec -c ./tools/applet.exe --child` | `b'SystemRoot=false WINDIR=false\n'` | `b'SystemRoot=false WINDIR=false\n'` | `b''` | 0 |

Here `$1` is the absolute tools directory and the script exports it as WINUXCMD_HOME. On Windows, run `rustc --edition=2021 applet.rs`, then `.\applet.exe D:/path/to/rubash.exe` on a volume supporting hardlinks. Compare the relative and absolute records. The copy is the ordinary native-image control. **UNVERIFIED on Windows** because this host cannot run the PE binaries.

## Test and build evidence

Linux counts are **passed / failed / ignored**. Rows overlap. Each module filter includes all Linux tests in that changed source file, including tests outside the PR's name filter.

| Linux test scope | Main | PR head |
| --- | ---: | ---: |
| `src/builtins/exec/spawn_and_options/process.rs` | 3 / 0 / 0 | 3 / 0 / 0 |
| `src/executor/path/clean_windows_env.rs` | 3 / 0 / 0 | 3 / 0 / 0 |
| `src/executor/external_inner/mod.rs` (inline prefix tests) | 1 / 0 / 0 | 1 / 0 / 0 |
| `src/executor/external_inner/guards_diag/env_command.rs` | No inline tests | No inline tests |
| `tests/issues_5000_5199/issue5189_clean_native_env.rs` from each revision | 4 / 0 / 0 | 5 / 0 / 1 |
| PR version of that integration file compiled separately against each binary | 5 / 0 / 1 | 5 / 0 / 1 |
| PR description's filter, all four targets | 20 / 0 / 0 | 21 / 0 / 1 |
| Portable directory helper with three additional fallback tests | 6 / 0 / 0 | 6 / 0 / 0 |
| Entire `--lib` | 1715 / 0 / 4 | 1715 / 0 / 4 |
| Entire `--test issues_4200_4299` | 709 / 11 / 0 | 713 / 8 / 1 |

The PR filter gave 4 passes for the library, 9 for `issues_1500_1699`, 3 for `issues_2000_2299` and 4 → 5 for `issues_4200_4299`. The latter registers the touched integration file at `tests/issues_4200_4299.rs:353–354`. The added `issue5189_probe_exports` is ignored by the top-level harness. Its passing parent explicitly runs it under both launch forms and checks its success message. Compiling that exact file against main showed that this extra Linux test already passes there. The prepared bridge/shebang test and PowerShell test are gated to Windows.

The [fallback harness](verify-pr5486/fallback.rs) passes `None` as the directory query result to the unchanged `add_system_directories` function. Its three additional tests verify separate per-key lookups, rejection of missing, empty and NUL-containing session values without losing the other key, and preservation of a mixed-case empty override. The other three tests in that run are the file's own tests.

### Broader Linux results

The main integration run reached the 600-second bound after 700 passes and 7 failures. I compared completed test names against the test binary's `--list`, ran the 13 unfinished names with `--exact --test-threads=1`, and got 9 passes and 4 failures. The main total counts each name once. Head completed in one invocation. Its two additional test names are the export isolation test and its ignored helper. No main test name disappeared. Other compilation jobs were active during the broad runs.

I ran the [13 distinct failures](verify-pr5486/integration-rerun.txt) again on each compiled test binary, sequentially with one test thread and no concurrent compilation. Main returned **13 / 0 / 0** and head returned **12 / 1 / 0**. Only #4682 reproduced. The other failures included dead-pipe timeouts and timing thresholds. **UNVERIFIED — exact cause of the transient failures.** Those failures did not recur in isolation, and the initial main run stopped before libtest printed its complete failure details. I retained each original outcome. The #4332 sleep control uses **UNCALIBRATED — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**.

| Test | Main | Head | Main rerun | Head rerun |
| --- | --- | --- | --- | --- |
| `#4332 sequential_short_sleeps_pay_no_wait_quantum` | FAILED | ok | ok | ok |
| `#4332 spawn_loop_pays_no_wait_quantum` | FAILED | FAILED | ok | ok |
| `issue4535_capture_bound_fd3_background_large_output_completes` | FAILED | ok | ok | ok |
| `issue4535_capture_bound_fd3_large_output_completes` | FAILED | ok | ok | ok |
| `issue4649_malformed_posix_bracket_members_no_quadratic_scan` | FAILED | ok | ok | ok |
| `issue4682_exp8_compound_indexed_subscript_strips_gnu_ctlesc` | ok | FAILED | ok | FAILED |
| `issue5080_external_stage_streams_before_exit` | FAILED | ok | ok | ok |
| `issue5558_brace_group_loop_printf_dies_141` | FAILED | FAILED | ok | ok |
| `issue5558_function_loop_echo_dies_141` | ok | FAILED | ok | ok |
| `issue5558_nested_subshell_broken_pipe_does_not_abort_enclosing_group` | FAILED | FAILED | ok | ok |
| `issue5558_nested_subshell_runs_exit_trap_on_broken_pipe` | FAILED | FAILED | ok | ok |
| `issue5558_stage_exit_trap_broken_pipe_does_not_abort_parent_script` | FAILED | FAILED | ok | ok |
| `issue5558_subshell_loop_echo_dies_141` | FAILED | FAILED | ok | ok |

### Attribution of the #4682 difference

The #4682 test source is identical on all three revisions. As a separate control I built the PR's parent and compiled `tests/issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc.rs` against each binary. Main passed 3 / 0 / 0. The PR and its parent each returned 2 / 1 / 0, failing on the quoted compound `declare` case at line 38. I also ran [issue4682.sh](verify-pr5486/issue4682.sh) as an LF script with only PATH and LC_ALL set.

```text
main  b''  b'issue4682.sh: line 1: xy\x7fz: arithmetic syntax error: invalid arithmetic operator (error token is "\x7fz")\n'  1
head  b''  b'issue4682.sh: line 1: xy\x7fz: arithmetic syntax error: invalid arithmetic operator (error token is "\x7fz")\n'  0
base  b''  b'issue4682.sh: line 1: xy\x7fz: arithmetic syntax error: invalid arithmetic operator (error token is "\x7fz")\n'  0
```

Each row is revision, stdout, stderr and exit status. The PR's parent already exhibits this failure. Main includes `5ee01847c` from [#5523](https://github.com/unixwin/rubash/pull/5523), which changes the arithmetic error status in compound declarations. The PR lacks that commit. I excluded this difference from the verdict on #5486.

### Compilation and formatting

| Check | Main | PR head |
| --- | --- | --- |
| Linux `RUSTFLAGS="-D warnings" cargo check --locked` | Pass | Pass |
| MSVC x86-64 library and `issues_4200_4299`, warnings denied | Pass | Pass |
| MSVC ARM64 library and `issues_4200_4299`, warnings denied | Pass | Pass |
| MSVC x86-64 `--tests`, default Rust warnings | Pass, 3 warnings | Pass, 3 warnings |
| MSVC x86-64 `--tests`, warnings denied | Fail, 3 errors, exit 101 | Fail, 3 errors, exit 101 |
| Changed-file rustfmt, edition 2021, skip children | Pass | Pass |
| PR `git diff --check` | Pass | Pass |

The x86-64 library test build emitted three unused-import diagnostics covering four symbols on both revisions. Both affected files are identical between revisions. I also ran the same strict x86-64 `--tests` check at the PR description's older baseline `4bb22ae23ea73feb3aec531c255760c1141b8ead`. It exited 101 with the two errors cited there, `entry_ignored_key` and `windows_external_absolute_argument_needs_translation`. The additional diagnostic concerns the `exec_sniff` re-export introduced in `30364c085` and gated by `3aa2d7787`, both already in the PR parent.

- `src/builtins/trap/mod.rs:497:48` — `entry_ignored_key`
- `src/executor/path/mod.rs:35:49` — `MACHO_SNIFF_BYTES` and `read_exec_sniff_head`
- `src/executor/path/mod.rs:101:5` — `windows_external_absolute_argument_needs_translation`

The first default-warning x86-64 `--tests` run on main and the first strict x86-64 `--tests` run on head hit their time limits. Both were retried to completion. The table reports those completed results. Cargo separately warned about a redundant homepage in the manifest. I also checked the PR's command-line caveat. Literal `cargo check -- -D warnings` returned 1 on both with `unexpected argument '-D' found`. The table uses RUSTFLAGS to set the Rust warning policy.

## What remains unverified

- **UNVERIFIED — Windows runtime.** Linux cannot exercise CreateProcessW, the Win32 loader, actual GetSystemWindowsDirectoryW results, or an actual session lookup after a failed OS query. The injected-input fallback tests cover only the Rust decision logic. Native startup after unsetting both directory names and the Windows environment block's case folding and empty overrides still need Windows.
- **UNVERIFIED — Windows executables.** No Windows PowerShell, cmd.exe, Windows Node or Python Winsock was launched. The PowerShell integration test, cmd.exe environment listing and actual Windows shebang path require a Windows host. The Linux socket result provides no Winsock evidence.
- **UNVERIFIED — bridges and WinuxCmd on Windows.** The local names exercise classifier logic. Real SSH, SCP, SFTP, WSL and mosh path/argv handling, shell wrappers, WinuxCmd installation discovery and Win32 hardlink IDs require those Windows programs and filesystem APIs. The diagnostic also leaves Windows PATH, TMPDIR and general value conversion inactive.
- **UNVERIFIED — Windows-only unit test execution.** The prepared bridge and native shebang test in `process.rs`, the #5182 native conversion test, Windows-specific #5188 signal handling, and the #5186 native PATH, TMPDIR and child-pair conversions require Windows. Linux executes the Unix arms of shared tests.
- **UNVERIFIED — native test execution and WSL compatibility.** The MSVC checks produce no runnable test results. This Linux machine has no native Windows or WSL launcher and no calibrated WSL Bash 5.3.x. The native gate is `cargo test --locked --lib --test issues_4200_4299 issue5189` on Windows. It covers prepared bridge commands and the direct PowerShell launch. It does not launch real bridge clients or test every identity case.

## Reproduction

Use the pinned SHAs above in separate worktrees. Set `here` to this report's `verify-pr5486` directory, use the checkout's own `target` directory, and provide the pinned `third_party/bash` sources. I populated that directory from the local submodule archive in both worktrees. The probes need Python 3, Node, cc, dash, the standard Linux tools under /usr/bin and a filesystem supporting hardlinks. I unset BASH_ENV and WINUXSH_ROOT. The repository config forces one Rust test thread. Run these commands from each worktree, keeping each revision's output separately.

```sh
unset WINUXSH_ROOT BASH_ENV
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
git rev-parse HEAD
git status --short
cargo build --locked --bin rubash
target/debug/rubash --version
sha256sum target/debug/rubash
python3 "$here/probes.py" target/debug/rubash
python3 "$here/diagnostic.py"
rustc --edition=2021 -Dwarnings "$here/applet.rs" -o target/applet
timeout 90 target/applet "$PWD/target/debug/rubash"
cat src/executor/path/clean_windows_env.rs "$here/fallback.rs" | \
  rustc --edition=2021 -Dwarnings --test - --crate-name verify_fallback -o target/fallback
timeout 30 target/fallback --test-threads=1

cargo test --locked --lib --test issues_4200_4299 --test issues_1500_1699 \
  --test issues_2000_2299 -- issue5189 issue1806 issue2046_b2 external_exec_process
cargo test --locked --lib spawn_and_options::process::tests::
cargo test --locked --lib clean_windows_env::tests::
cargo test --locked --lib issue5186_prefix_env_tests::
cargo test --locked --test issues_4200_4299 issue5189_clean_native_env::
cargo test --locked --test issues_4200_4299
cargo test --locked --lib
# Equivalent isolated rerun through Cargo, after other builds finish
xargs -a "$here/integration-rerun.txt" timeout 900 cargo test --locked \
  --test issues_4200_4299 -- --exact --test-threads=1
git show 8019c98562edc5291a5975dd8d212704aa64998c:tests/issues_5000_5199/issue5189_clean_native_env.rs > target/portable.rs
CARGO_BIN_EXE_rubash="$PWD/target/debug/rubash" rustc --edition=2021 --test \
  target/portable.rs --crate-name issue5189 -o target/portable
timeout 60 target/portable --test-threads=1
RUSTFLAGS="-D warnings" cargo check --locked
git diff --check 305f14c0d...8019c9856
git diff --name-only 305f14c0d...8019c9856 | xargs rustfmt --edition 2021 --check --config skip_children=true
```

For the #4682 control, use main, head and the merge base. The last command runs from the script directory to preserve the exact diagnostic filename.

```sh
bin="$PWD/target/debug/rubash"
CARGO_BIN_EXE_rubash="$bin" rustc --edition=2021 --test \
  tests/issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc.rs -o target/case4682
timeout 60 target/case4682 --test-threads=1
(cd "$here" && env -i PATH=/usr/bin:/bin LC_ALL=C "$bin" --noprofile --norc issue4682.sh)
```

I used the installed MSVC Rust standard libraries, a writable copy of the Cargo registry, and Zig 0.14.1 from the ziglang wheel. The first setup attempts on main failed in cc-rs because Zig rejected the extra target triple and `zig ar` rejected MSVC archive options. Disabling cc-rs defaults and using `zig lib` resolved both. These checks use Zig's GNU Windows C headers and objects for the C/assembly build scripts. Rust targets MSVC throughout. No Windows executable was linked or run.

```sh
export CRATE_CC_NO_DEFAULTS=1
export CC_x86_64_pc_windows_msvc="zig cc -target x86_64-windows-gnu"
export AR_x86_64_pc_windows_msvc="zig lib"
export CC_aarch64_pc_windows_msvc="zig cc -target aarch64-windows-gnu"
export AR_aarch64_pc_windows_msvc="zig lib"
for target in x86_64-pc-windows-msvc aarch64-pc-windows-msvc
do
  rustc --edition=2021 -Dwarnings --emit=metadata --target "$target" "$here/applet.rs" -o "target/$target.rmeta"
  RUSTFLAGS="-D warnings" cargo check --locked --target "$target" --lib --test issues_4200_4299
done
RUSTFLAGS="-D warnings" cargo check -j 3 --locked --tests --target x86_64-pc-windows-msvc
RUSTFLAGS="" cargo check -j 3 --locked --tests --target x86_64-pc-windows-msvc
```
