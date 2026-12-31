# C40 · `typeset` and `declare` attributes

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

**215 original probes · 201 MATCH · 14 DIFFERENCE**

Rubash removed populated members of readonly associative and indexed arrays ([r17](#r17-removing-a-readonly-associative-member), [r31](#r31-removing-a-readonly-indexed-member)). It also left integer and uppercase loop words unchanged ([i16](#i16-integer-loop-assignments), [c13](#c13-uppercase-loop-assignments)). The nameref differences involved chain depth, nounset, existence tests and indirect expansion. All probes grouped under export or declaration listings matched.

[Run details](#run-details) · [Difference dossiers](#difference-dossiers) · [Probe index](#probe-index) · [Raw results](c40-typeset-battery/results.jsonl)

| Primary family | Options | Probes | MATCH | DIFFERENCE | Dossiers |
|---|---|---:|---:|---:|---|
| [Integer assignment](#integer-assignment) | `-i` | 23 | 22 | 1 | [i16](#i16-integer-loop-assignments) |
| [Case conversion](#case-conversion) | `-l`, `-u` | 23 | 22 | 1 | [c13](#c13-uppercase-loop-assignments) |
| [Indexed arrays](#indexed-arrays) | `-a` | 22 | 22 | 0 | — |
| [Associative arrays and conversions](#associative-arrays-and-conversions) | `-A` | 25 | 22 | 3 | [m17](#m17-conflicting-array-flags), [m22](#m22-quoted-indexed-expansion), [m25](#m25-quoted-positional-parameters) |
| [Namerefs, chains and cycles](#namerefs-chains-and-cycles) | `-n` | 34 | 30 | 4 | [n29](#n29-nameref-depth-warning), [n30](#n30-cycle-under-nounset), [n31](#n31-existence-test-on-a-cycle), [n32](#n32-indirect-expansion-on-a-cycle) |
| [Readonly enforcement](#readonly-enforcement) | `-r` | 32 | 27 | 5 | [r06](#r06-adding-lowercase-to-a-readonly-name), [r09](#r09-read-into-two-destinations), [r17](#r17-removing-a-readonly-associative-member), [r31](#r31-removing-a-readonly-indexed-member), [r32](#r32-subscripted-unset-on-a-readonly-scalar) |
| [Export and child environments](#export-and-child-environments) | `-x` | 24 | 24 | 0 | — |
| [Declaration listings](#declaration-listings) | `-p`, `+p` | 32 | 32 | 0 | — |
| **All originals** | | **215** | **201** | **14** | |

Among the original differences, 5 changed only stdout, 3 changed only stderr, 3 changed both streams with equal exit status, and 3 changed all three. Each probe counts once under its primary family. The 14 reduced scripts are excluded from these totals.

## Run details

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

These measurements compare this Cloud environment’s system Bash with the Rubash debug build. The project’s WSL reference was outside this run. A difference describes this pair of binaries and does not establish a defect against another release.

| Executable | Reported identity | SHA-256 |
|---|---|---|
| `target/debug/rubash` | `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` · `build: 305f14c0d (debug)` | `41aa6cede8e5f1223aa1a0d9d9c79a5080039105efb7c1921d3c9622ea2a2cfe` |
| `/usr/bin/bash` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | `223fe8564b60636bc738b6178d3ba9a50ef7d791266b0efae6363bb716e4c47f` |

I built Rubash with `cargo build --locked --bin rubash` at `main` commit `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. I wrote these scripts for C40 without importing published test cases. Every original has a distinct script body even after removing its description.

- [run.py](c40-typeset-battery/run.py) starts each executable in a fresh process. It passes the same script basename as the sole argument and sets the working directory to the file’s parent. All scripts use LF line endings. Stdin is `/dev/null` unless the script redirects it.
- The initial environment contains only `PATH=/usr/bin:/bin`, `LC_ALL=C`, `HOME=/nonexistent` and `TZ=UTC`. Export probes use `/usr/bin/printenv` to inspect named variables in a child. Listings in p24–p28 use `/usr/bin/grep` inside the probe to select `c40_` bindings and exclude unrelated shell state.
- The runner reads separate stdout and stderr byte streams and compares them without decoding, sorting, trimming or rewriting paths. **MATCH** requires both streams and the process exit status to agree. Any inequality gives **DIFFERENCE**. A matching failure still counts as a match. The runner aborts on a signal or a five-second timeout. All recorded runs completed normally.
- The [JSON Lines file](c40-typeset-battery/results.jsonl) contains one record per script, with source SHA-256, version label, verdict, differing fields, integer exit statuses and both streams in lowercase hexadecimal. An empty string represents zero bytes. The replay check verified all 229 records, including the reductions.

### Replay

Run from the repository root with the same tools and system Bash version. The check compares a fresh run to the saved records. Omit `--check` to print new JSON Lines to stdout.

```sh
cargo build --locked --bin rubash
python3 cloud-reports/c40-typeset-battery/run.py --check
```

For a single case, use the script’s own directory and basename so diagnostics include the same source name. This example runs the minimized [r09](#r09-read-into-two-destinations) case with the runner’s stdin and environment.

```sh
root=$PWD
cd cloud-reports/c40-typeset-battery/repros
for shell in "$root/target/debug/rubash" /usr/bin/bash; do
  env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent TZ=UTC "$shell" r09.sh </dev/null
  printf 'status=%s\n' "$?"
done
```

## Difference dossiers

I removed setup and observation commands, shortened identifiers and inputs, and reduced arrays, chains and cycles while preserving the operation that distinguished the shells. I ran each reduced file under both binaries. These are the smallest reproductions I verified for their respective triggers. To check for further reductions, I deleted one byte, whitespace-delimited word or line at a time, keeping the final LF. I compared each shell’s new capture to its own reduced capture. Only r17 and r31 allowed an output-preserving deletion. Dropping `=` there leaves no initialized member, so both reproductions keep it to exercise removal of an existing element.

Each dossier includes the minimized file verbatim and shows its capture alongside the original’s. Streams use Python bytes literals. `b''` means zero bytes, `\n` denotes an LF byte, and `\\` denotes one backslash. The `status` field is the process exit code. A trailing observation command can change that code. Diagnostic line numbers refer to the file actually run.

### i16 Integer loop assignments

**DIFFERENCE** · [Original](c40-typeset-battery/probes/i16.sh) · [Minimized repro](c40-typeset-battery/repros/i16.sh)

Rubash printed the expression text on every iteration. Bash printed the results of evaluating it. In [i23](c40-typeset-battery/probes/i23.sh) both evaluated the same words when the assignment ran inside the loop body. The reduction uses one word, `a`, which is an unset arithmetic operand.

```bash
typeset -i x
for x in a;{ echo $x;}
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'5+6\n2**3\npos+1\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'11\n8\n9\n'
bash.stderr    = b''

minimized   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'a\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'0\n'
bash.stderr    = b''
```

### c13 Uppercase loop assignments

**DIFFERENCE** · [Original](c40-typeset-battery/probes/c13.sh) · [Minimized repro](c40-typeset-battery/repros/c13.sh)

Rubash preserved the spelling of both loop words. Bash uppercased them. Assigning inside the loop body in [c23](c40-typeset-battery/probes/c23.sh) produced uppercase text in both shells. One lowercase letter is enough to distinguish the two loop assignments.

```bash
typeset -u x
for x in a;{ echo $x;}
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'ash\nbEeCh\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'ASH\nBEECH\n'
bash.stderr    = b''

minimized   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'a\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'A\n'
bash.stderr    = b''
```

### m17 Conflicting array flags

**DIFFERENCE** · [Original](c40-typeset-battery/probes/m17.sh) · [Minimized repro](c40-typeset-battery/repros/m17.sh)

With a name present, Rubash reported an invalid option and the following lookup failed. Bash reported a conversion error and the lookup printed an associative declaration. The first command alone exposes the diagnostic and status differences. With no operand, [m23](c40-typeset-battery/probes/m23.sh) produced no output in either shell.

```bash
declare -aA a
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr, status
rubash.status  = 1
rubash.stdout  = b'2\n'
rubash.stderr  = b'm17.sh: line 2: declare: -a: invalid option\nm17.sh: line 4: declare: map: not found\n'
bash.status    = 0
bash.stdout    = b'1\ndeclare -A map\n'
bash.stderr    = b'm17.sh: line 2: declare: map: cannot convert associative to indexed array\n'

minimized   differing fields = stderr, status
rubash.status  = 2
rubash.stdout  = b''
rubash.stderr  = b'm17.sh: line 1: declare: -a: invalid option\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'm17.sh: line 1: declare: a: cannot convert associative to indexed array\n'
```

### m22 Quoted indexed expansion

**DIFFERENCE** · [Original](c40-typeset-battery/probes/m22.sh) · [Minimized repro](c40-typeset-battery/repros/m22.sh)

Rubash returned both values for the requested keys. Bash selected both missing-key defaults. The separately quoted elements in [m24](c40-typeset-battery/probes/m24.sh) gave the same values in both shells. The reduction uses key `0` so that `$b` inspects it directly.

```bash
a=(0 x)
typeset -A b=("${a[@]}")
echo $b
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'a b:c\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'missing:missing\n'
bash.stderr    = b''

minimized   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'x\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'\n'
bash.stderr    = b''
```

### m25 Quoted positional parameters

**DIFFERENCE** · [Original](c40-typeset-battery/probes/m25.sh) · [Minimized repro](c40-typeset-battery/repros/m25.sh)

The listing shows two key/value pairs in Rubash. Bash listed one key containing all four words and assigned it an empty value. The reduction keeps two words and reads key `0`. The corresponding indexed-array expansion is [m22](#m22-quoted-indexed-expansion).

```bash
set 0 x
typeset -A a=("$@")
echo $a
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'declare -A labels=([pear]="green" [fig]="ripe" )\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'declare -A labels=(["fig ripe pear green"]="" )\n'
bash.stderr    = b''

minimized   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'x\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'\n'
bash.stderr    = b''
```

### n29 Nameref depth warning

**DIFFERENCE** · [Original](c40-typeset-battery/probes/n29.sh) · [Minimized repro](c40-typeset-battery/repros/n29.sh)

The nine-link probe gave identical stdout and exit status. Only Rubash warned about the depth, twice during expansion and once on assignment. The eight-link chain in [n33](c40-typeset-battery/probes/n33.sh) reached its target in both shells. A single write through nine links retains the warning.

```bash
declare -n a=b b=c c=d d=e e=f f=g g=h h=i i=j
a=
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stderr
rubash.status  = 0
rubash.stdout  = b'missing\n1:bottom\n'
rubash.stderr  = b'n29.sh: line 4: warning: top: maximum nameref depth (8) exceeded\nn29.sh: line 4: warning: top: maximum nameref depth (8) exceeded\nn29.sh: line 5: warning: top: maximum nameref depth (8) exceeded\n'
bash.status    = 0
bash.stdout    = b'missing\n1:bottom\n'
bash.stderr    = b''

minimized   differing fields = stderr
rubash.status  = 1
rubash.stdout  = b''
rubash.stderr  = b'n29.sh: line 2: warning: a: maximum nameref depth (8) exceeded\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b''
```

### n30 Cycle under nounset

**DIFFERENCE** · [Original](c40-typeset-battery/probes/n30.sh) · [Minimized repro](c40-typeset-battery/repros/n30.sh)

Both shells warned about the cycle. Rubash continued and printed an empty line. Bash also reported an unbound variable and exited with status `1`. The bare expansion in the reduction isolates that exit. See [n18](c40-typeset-battery/probes/n18.sh) for cyclic expansion with nounset off.

```bash
set -u
declare -n a=b b=a
$a
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr, status
rubash.status  = 0
rubash.stdout  = b'\n'
rubash.stderr  = b'n30.sh: line 4: warning: inner: circular name reference\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'n30.sh: line 4: warning: inner: circular name reference\nn30.sh: line 4: inner: unbound variable\n'

minimized   differing fields = stderr, status
rubash.status  = 0
rubash.stdout  = b''
rubash.stderr  = b'n30.sh: line 3: warning: a: circular name reference\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'n30.sh: line 3: warning: a: circular name reference\nn30.sh: line 3: a: unbound variable\n'
```

### n31 Existence test on a cycle

**DIFFERENCE** · [Original](c40-typeset-battery/probes/n31.sh) · [Minimized repro](c40-typeset-battery/repros/n31.sh)

Both shells returned false for `-v`. Only Bash warned about a circular reference. The shorter `[ -v a ]` form retains the warning difference seen with `[[ -v ring ]]`. The acyclic chain in [n34](c40-typeset-battery/probes/n34.sh) ended at a missing name without a warning.

```bash
typeset -n a=b b=a
[ -v a ]
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stderr
rubash.status  = 0
rubash.stdout  = b'1\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'1\n'
bash.stderr    = b'n31.sh: line 3: warning: ring: circular name reference\n'

minimized   differing fields = stderr
rubash.status  = 1
rubash.stdout  = b''
rubash.stderr  = b''
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'n31.sh: line 2: warning: a: circular name reference\n'
```

### n32 Indirect expansion on a cycle

**DIFFERENCE** · [Original](c40-typeset-battery/probes/n32.sh) · [Minimized repro](c40-typeset-battery/repros/n32.sh)

Rubash printed `target=one` for the three-link cycle. Bash rejected the indirect expansion and stopped. Two links still produce the error and exit difference. The `:` builtin lets expansion run without printing its value.

```bash
declare -n a=b b=a
: ${!a}
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr, status
rubash.status  = 0
rubash.stdout  = b'target=one\n'
rubash.stderr  = b''
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'n32.sh: line 3: two: invalid indirect expansion\n'

minimized   differing fields = stderr, status
rubash.status  = 0
rubash.stdout  = b''
rubash.stderr  = b''
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'n32.sh: line 2: a: invalid indirect expansion\n'
```

### r06 Adding lowercase to a readonly name

**DIFFERENCE** · [Original](c40-typeset-battery/probes/r06.sh) · [Minimized repro](c40-typeset-battery/repros/r06.sh)

Rubash rejected the flag change and retained only `-r`. Bash added both flags while leaving the spelling of `Teal` intact. Lowercase alone triggers the difference on an uninitialized readonly declaration. Export alone succeeded in [x16](c40-typeset-battery/probes/x16.sh).

```bash
declare -r a
declare -l a
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr
rubash.status  = 0
rubash.stdout  = b'1\ndeclare -r shade="Teal"\n'
rubash.stderr  = b'r06.sh: line 3: declare: shade: readonly variable\n'
bash.status    = 0
bash.stdout    = b'0\ndeclare -rxl shade="Teal"\n'
bash.stderr    = b''

minimized   differing fields = stderr, status
rubash.status  = 1
rubash.stdout  = b''
rubash.stderr  = b'r06.sh: line 2: declare: a: readonly variable\n'
bash.status    = 0
bash.stdout    = b''
bash.stderr    = b''
```

### r09 Read into two destinations

**DIFFERENCE** · [Original](c40-typeset-battery/probes/r09.sh) · [Minimized repro](c40-typeset-battery/repros/r09.sh)

The diagnostic and both variable values agreed. The original printed the status of `read` and then exited successfully. The reduction lets `read` set the process status and still separates the shells at EOF. A single readonly destination in [r29](c40-typeset-battery/probes/r29.sh) gave status `1` for `read` in both shells.

```bash
declare -r a
read a b
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout
rubash.status  = 0
rubash.stdout  = b'2/old/before\n'
rubash.stderr  = b'r09.sh: line 4: a: readonly variable\n'
bash.status    = 0
bash.stdout    = b'1/old/before\n'
bash.stderr    = b'r09.sh: line 4: a: readonly variable\n'

minimized   differing fields = status
rubash.status  = 2
rubash.stdout  = b''
rubash.stderr  = b'r09.sh: line 2: a: readonly variable\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'r09.sh: line 2: a: readonly variable\n'
```

### r17 Removing a readonly associative member

**DIFFERENCE** · [Original](c40-typeset-battery/probes/r17.sh) · [Minimized repro](c40-typeset-battery/repros/r17.sh)

The original shows that Rubash removed key `k`. Bash rejected the operation and retained `value`. Both rejected removal of the whole binding in [r30](c40-typeset-battery/probes/r30.sh). The reduction creates an empty value at key `0` before attempting removal. Using `declare -Ar a` on the first line gave the same reduced captures for an absent key.

```bash
declare -Ar a=
unset a[0]
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr
rubash.status  = 0
rubash.stdout  = b'0:gone\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'1:value\n'
bash.stderr    = b'r17.sh: line 3: unset: cell: cannot unset: readonly variable\n'

minimized   differing fields = stderr, status
rubash.status  = 0
rubash.stdout  = b''
rubash.stderr  = b''
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'r17.sh: line 2: unset: a: cannot unset: readonly variable\n'
```

### r31 Removing a readonly indexed member

**DIFFERENCE** · [Original](c40-typeset-battery/probes/r31.sh) · [Minimized repro](c40-typeset-battery/repros/r31.sh)

Rubash removed a populated indexed element. Bash preserved it and issued a readonly diagnostic. Both rejected overwriting a readonly indexed element in [r15](c40-typeset-battery/probes/r15.sh). The reduction moves the existing element to index `0`. Using `declare -ar a` on the first line gave the same reduced captures for an absent element.

```bash
declare -ar a=
unset a[0]
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stdout, stderr
rubash.status  = 0
rubash.stdout  = b'0:gone\n'
rubash.stderr  = b''
bash.status    = 0
bash.stdout    = b'1:value\n'
bash.stderr    = b'r31.sh: line 3: unset: cell: cannot unset: readonly variable\n'

minimized   differing fields = stderr, status
rubash.status  = 0
rubash.stdout  = b''
rubash.stderr  = b''
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'r31.sh: line 2: unset: a: cannot unset: readonly variable\n'
```

### r32 Subscripted unset on a readonly scalar

**DIFFERENCE** · [Original](c40-typeset-battery/probes/r32.sh) · [Minimized repro](c40-typeset-battery/repros/r32.sh)

Neither shell removed the scalar. Rubash reported that the name was not an array. Bash reported that it was readonly. An empty but bound scalar retains the two different diagnostics and the same failure status.

```bash
declare -r a=
unset a[0]
```

```text
UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)

original   differing fields = stderr
rubash.status  = 0
rubash.stdout  = b'1:value\n'
rubash.stderr  = b'r32.sh: line 3: unset: cell: not an array variable\n'
bash.status    = 0
bash.stdout    = b'1:value\n'
bash.stderr    = b'r32.sh: line 3: unset: cell: cannot unset: readonly variable\n'

minimized   differing fields = stderr
rubash.status  = 1
rubash.stdout  = b''
rubash.stderr  = b'r32.sh: line 2: unset: a: not an array variable\n'
bash.status    = 1
bash.stdout    = b''
bash.stderr    = b'r32.sh: line 2: unset: a: cannot unset: readonly variable\n'
```

## Probe index

Each ID opens the original script. Each DIFFERENCE links to its dossier. Exit codes are shown in Rubash / system Bash order. The differing fields describe the original run.

### Integer assignment

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [i01](c40-typeset-battery/probes/i01.sh) | Evaluate precedence on the first binding | MATCH | 0 / 0 | — |
| [i02](c40-typeset-battery/probes/i02.sh) | Reevaluate a variable containing an expression after its operand changes | MATCH | 0 / 0 | — |
| [i03](c40-typeset-battery/probes/i03.sh) | Set the attribute on existing text, then assign the same text | MATCH | 0 / 0 | — |
| [i04](c40-typeset-battery/probes/i04.sh) | Add a product using integer append | MATCH | 0 / 0 | — |
| [i05](c40-typeset-battery/probes/i05.sh) | Append on the declaration that first adds the integer flag | MATCH | 0 / 0 | — |
| [i06](c40-typeset-battery/probes/i06.sh) | Remove integer mode before a textual append | MATCH | 0 / 0 | — |
| [i07](c40-typeset-battery/probes/i07.sh) | Use binary, hexadecimal and octal operands in one expression | MATCH | 0 / 0 | — |
| [i08](c40-typeset-battery/probes/i08.sh) | Feed a negative dividend to truncating division and remainder | MATCH | 0 / 0 | — |
| [i09](c40-typeset-battery/probes/i09.sh) | Capture the side effect of a postincrement | MATCH | 0 / 0 | — |
| [i10](c40-typeset-battery/probes/i10.sh) | Take the safe arm of a conditional expression | MATCH | 0 / 0 | — |
| [i11](c40-typeset-battery/probes/i11.sh) | Distinguish a declared integer from an empty assignment | MATCH | 0 / 0 | — |
| [i12](c40-typeset-battery/probes/i12.sh) | Use an unset arithmetic operand in a shift | MATCH | 0 / 0 | — |
| [i13](c40-typeset-battery/probes/i13.sh) | Assign text to an integer through printf -v | MATCH | 0 / 0 | — |
| [i14](c40-typeset-battery/probes/i14.sh) | Coerce the value returned by read | MATCH | 0 / 0 | — |
| [i15](c40-typeset-battery/probes/i15.sh) | Assign through a default-value expansion | MATCH | 0 / 0 | — |
| [i16](c40-typeset-battery/probes/i16.sh) | Coerce each loop variable assignment | [DIFFERENCE](#i16-integer-loop-assignments) | 0 / 0 | stdout |
| [i17](c40-typeset-battery/probes/i17.sh) | Use a command substitution as the arithmetic input | MATCH | 0 / 0 | — |
| [i18](c40-typeset-battery/probes/i18.sh) | Shadow a textual global with a local integer | MATCH | 0 / 0 | — |
| [i19](c40-typeset-battery/probes/i19.sh) | Observe division by zero and whether the next line runs | MATCH | 0 / 0 | — |
| [i20](c40-typeset-battery/probes/i20.sh) | Reject a digit outside the explicit base at declaration | MATCH | 0 / 0 | — |
| [i21](c40-typeset-battery/probes/i21.sh) | Apply comma sequencing with a second assignment | MATCH | 0 / 0 | — |
| [i22](c40-typeset-battery/probes/i22.sh) | Observe the signed boundary after addition | MATCH | 0 / 0 | — |
| [i23](c40-typeset-battery/probes/i23.sh) | Evaluate integer assignments in the loop body | MATCH | 0 / 0 | — |

### Case conversion

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [c01](c40-typeset-battery/probes/c01.sh) | Lowercase punctuation-delimited ASCII text on declaration | MATCH | 0 / 0 | — |
| [c02](c40-typeset-battery/probes/c02.sh) | Uppercase a quoted expansion while preserving spaces | MATCH | 0 / 0 | — |
| [c03](c40-typeset-battery/probes/c03.sh) | Add uppercase mode to an already bound value | MATCH | 0 / 0 | — |
| [c04](c40-typeset-battery/probes/c04.sh) | Append mixed case after setting lowercase mode | MATCH | 0 / 0 | — |
| [c05](c40-typeset-battery/probes/c05.sh) | Append and enable uppercase in the same declaration | MATCH | 0 / 0 | — |
| [c06](c40-typeset-battery/probes/c06.sh) | Switch from lowercase to uppercase without a new initial value | MATCH | 0 / 0 | — |
| [c07](c40-typeset-battery/probes/c07.sh) | Apply both case flags in one option group, lowercase last | MATCH | 0 / 0 | — |
| [c08](c40-typeset-battery/probes/c08.sh) | Apply opposite case flags as separate options, uppercase last | MATCH | 0 / 0 | — |
| [c09](c40-typeset-battery/probes/c09.sh) | Turn off uppercase before plain assignment | MATCH | 0 / 0 | — |
| [c10](c40-typeset-battery/probes/c10.sh) | Clear the inactive flag and keep the active case constraint | MATCH | 0 / 0 | — |
| [c11](c40-typeset-battery/probes/c11.sh) | Store formatted output directly in a lowercase variable | MATCH | 0 / 0 | — |
| [c12](c40-typeset-battery/probes/c12.sh) | Fold the final read field including embedded spaces | MATCH | 0 / 0 | — |
| [c13](c40-typeset-battery/probes/c13.sh) | Apply uppercase to for-loop assignments | [DIFFERENCE](#c13-uppercase-loop-assignments) | 0 / 0 | stdout |
| [c14](c40-typeset-battery/probes/c14.sh) | Capture substitution output in a lowercase variable | MATCH | 0 / 0 | — |
| [c15](c40-typeset-battery/probes/c15.sh) | Assign an uppercase default via parameter expansion | MATCH | 0 / 0 | — |
| [c16](c40-typeset-battery/probes/c16.sh) | Preserve literal glob and dollar characters while folding | MATCH | 0 / 0 | — |
| [c17](c40-typeset-battery/probes/c17.sh) | Check folding of high bytes in the C locale | MATCH | 0 / 0 | — |
| [c18](c40-typeset-battery/probes/c18.sh) | Keep a local lowercase binding separate from a global uppercase one | MATCH | 0 / 0 | — |
| [c19](c40-typeset-battery/probes/c19.sh) | Assign through a reference to a lowercase target | MATCH | 0 / 0 | — |
| [c20](c40-typeset-battery/probes/c20.sh) | Apply integer and case flags to an expression naming a lowercase variable | MATCH | 0 / 0 | — |
| [c21](c40-typeset-battery/probes/c21.sh) | Inspect case attributes after unset and rebind inside a function | MATCH | 0 / 0 | — |
| [c22](c40-typeset-battery/probes/c22.sh) | Preserve tab and newline bytes between letters on append | MATCH | 0 / 0 | — |
| [c23](c40-typeset-battery/probes/c23.sh) | Assign inside the loop body with an untyped control variable | MATCH | 0 / 0 | — |

### Indexed arrays

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [a01](c40-typeset-battery/probes/a01.sh) | Promote a scalar to an indexed array and set a distant element | MATCH | 0 / 0 | — |
| [a02](c40-typeset-battery/probes/a02.sh) | Evaluate a variable name as an arithmetic index | MATCH | 0 / 0 | — |
| [a03](c40-typeset-battery/probes/a03.sh) | Mix explicit indices, a hole, and implicit positions in a compound assignment | MATCH | 0 / 0 | — |
| [a04](c40-typeset-battery/probes/a04.sh) | Index backward over a hole and overwrite the last element | MATCH | 0 / 0 | — |
| [a05](c40-typeset-battery/probes/a05.sh) | Recompute the append index after deleting the highest element | MATCH | 0 / 0 | — |
| [a06](c40-typeset-battery/probes/a06.sh) | Append text at index zero of a sparse array | MATCH | 0 / 0 | — |
| [a07](c40-typeset-battery/probes/a07.sh) | Use element append on a populated index and an absent index | MATCH | 0 / 0 | — |
| [a08](c40-typeset-battery/probes/a08.sh) | Combine an index side effect with integer evaluation | MATCH | 0 / 0 | — |
| [a09](c40-typeset-battery/probes/a09.sh) | Compound initialization and element append with integer mode | MATCH | 0 / 0 | — |
| [a10](c40-typeset-battery/probes/a10.sh) | Apply uppercase to indexed values written in different ways | MATCH | 0 / 0 | — |
| [a11](c40-typeset-battery/probes/a11.sh) | Add lowercase mode to an existing array and rewrite one member | MATCH | 0 / 0 | — |
| [a12](c40-typeset-battery/probes/a12.sh) | Slice a sparse indexed array starting at a missing position | MATCH | 0 / 0 | — |
| [a13](c40-typeset-battery/probes/a13.sh) | Distinguish an empty element, a hole and an absent zeroth element | MATCH | 0 / 0 | — |
| [a14](c40-typeset-battery/probes/a14.sh) | Declare using subscript syntax without initializing an element | MATCH | 0 / 0 | — |
| [a15](c40-typeset-battery/probes/a15.sh) | Clear indexed elements through a star subscript and list the binding | MATCH | 0 / 0 | — |
| [a16](c40-typeset-battery/probes/a16.sh) | Try to remove the indexed attribute from an empty array | MATCH | 0 / 0 | — |
| [a17](c40-typeset-battery/probes/a17.sh) | Request an associative binding for a populated indexed array | MATCH | 0 / 0 | — |
| [a18](c40-typeset-battery/probes/a18.sh) | Assign a negative index with no last element | MATCH | 0 / 0 | — |
| [a19](c40-typeset-battery/probes/a19.sh) | Reinitialize an array using an expansion of its old values | MATCH | 0 / 0 | — |
| [a20](c40-typeset-battery/probes/a20.sh) | Read split input into an integer array with a prior sparse value | MATCH | 0 / 0 | — |
| [a21](c40-typeset-battery/probes/a21.sh) | Assign multiline mapfile output to a lowercase indexed array | MATCH | 0 / 0 | — |
| [a22](c40-typeset-battery/probes/a22.sh) | Inherit an indexed value locally and append in the function | MATCH | 0 / 0 | — |

### Associative arrays and conversions

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [m01](c40-typeset-battery/probes/m01.sh) | Keep a variable name literal as an associative key | MATCH | 0 / 0 | — |
| [m02](c40-typeset-battery/probes/m02.sh) | Distinguish leading zeros, arithmetic text and decimal keys | MATCH | 0 / 0 | — |
| [m03](c40-typeset-battery/probes/m03.sh) | Expand a key with whitespace and glob characters | MATCH | 0 / 0 | — |
| [m04](c40-typeset-battery/probes/m04.sh) | Initialize with alternating keys and values and a dangling key | MATCH | 0 / 0 | — |
| [m05](c40-typeset-battery/probes/m05.sh) | Overwrite a duplicate key during compound initialization | MATCH | 0 / 0 | — |
| [m06](c40-typeset-battery/probes/m06.sh) | Append to an existing key inside a compound assignment | MATCH | 0 / 0 | — |
| [m07](c40-typeset-battery/probes/m07.sh) | Use unindexed assignment to introduce key zero | MATCH | 0 / 0 | — |
| [m08](c40-typeset-battery/probes/m08.sh) | Keep case-sensitive keys distinct under uppercase value conversion | MATCH | 0 / 0 | — |
| [m09](c40-typeset-battery/probes/m09.sh) | Evaluate an expression on an associative integer append | MATCH | 0 / 0 | — |
| [m10](c40-typeset-battery/probes/m10.sh) | Distinguish negative-looking keys from relative positions | MATCH | 0 / 0 | — |
| [m11](c40-typeset-battery/probes/m11.sh) | Expand a subscript in an unset operand | MATCH | 0 / 0 | — |
| [m12](c40-typeset-battery/probes/m12.sh) | Unset the literal star key beside an at-sign and an ordinary key | MATCH | 0 / 0 | — |
| [m13](c40-typeset-battery/probes/m13.sh) | Reject an empty key expanded in a simple assignment | MATCH | 0 / 0 | — |
| [m14](c40-typeset-battery/probes/m14.sh) | Try to remove the associative attribute | MATCH | 0 / 0 | — |
| [m15](c40-typeset-battery/probes/m15.sh) | Try to redeclare an associative variable as indexed | MATCH | 0 / 0 | — |
| [m16](c40-typeset-battery/probes/m16.sh) | Promote a nonempty scalar to associative and retain the old value | MATCH | 0 / 0 | — |
| [m17](c40-typeset-battery/probes/m17.sh) | Resolve conflicting array flags in one invocation | [DIFFERENCE](#m17-conflicting-array-flags) | 1 / 0 | stdout, stderr, status |
| [m18](c40-typeset-battery/probes/m18.sh) | Store an empty associative value and test presence | MATCH | 0 / 0 | — |
| [m19](c40-typeset-battery/probes/m19.sh) | Replace all entries by a new compound value | MATCH | 0 / 0 | — |
| [m20](c40-typeset-battery/probes/m20.sh) | Address an associative element using printf -v | MATCH | 0 / 0 | — |
| [m21](c40-typeset-battery/probes/m21.sh) | Use a literal closing bracket in a key via a variable | MATCH | 0 / 0 | — |
| [m22](c40-typeset-battery/probes/m22.sh) | Split a single array expansion into alternating associative fields | [DIFFERENCE](#m22-quoted-indexed-expansion) | 0 / 0 | stdout |
| [m23](c40-typeset-battery/probes/m23.sh) | Supply both array flags without a name | MATCH | 0 / 0 | — |
| [m24](c40-typeset-battery/probes/m24.sh) | Pass four separately quoted members to an associative initializer | MATCH | 0 / 0 | — |
| [m25](c40-typeset-battery/probes/m25.sh) | Inspect keys formed from quoted positional parameters | [DIFFERENCE](#m25-quoted-positional-parameters) | 0 / 0 | stdout |

### Namerefs, chains and cycles

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [n01](c40-typeset-battery/probes/n01.sh) | Write through a three-link chain and inspect its ultimate name | MATCH | 0 / 0 | — |
| [n02](c40-typeset-battery/probes/n02.sh) | Create an absent target by appending through a chain | MATCH | 0 / 0 | — |
| [n03](c40-typeset-battery/probes/n03.sh) | Resolve an integer append through two links | MATCH | 0 / 0 | — |
| [n04](c40-typeset-battery/probes/n04.sh) | Change the middle binding using a second nameref declaration | MATCH | 0 / 0 | — |
| [n05](c40-typeset-battery/probes/n05.sh) | Disable a nameref and update its former target independently | MATCH | 0 / 0 | — |
| [n06](c40-typeset-battery/probes/n06.sh) | Detach and assign in one declaration | MATCH | 0 / 0 | — |
| [n07](c40-typeset-battery/probes/n07.sh) | Remove the intermediate reference without removing its referent | MATCH | 0 / 0 | — |
| [n08](c40-typeset-battery/probes/n08.sh) | Unset through two links and re-create the final binding | MATCH | 0 / 0 | — |
| [n09](c40-typeset-battery/probes/n09.sh) | Bind to an element whose index changes between accesses | MATCH | 0 / 0 | — |
| [n10](c40-typeset-battery/probes/n10.sh) | Target an associative element from a second reference | MATCH | 0 / 0 | — |
| [n11](c40-typeset-battery/probes/n11.sh) | Subscript a reference to an indexed array and append a list | MATCH | 0 / 0 | — |
| [n12](c40-typeset-battery/probes/n12.sh) | Install an attribute through a reference to a scalar | MATCH | 0 / 0 | — |
| [n13](c40-typeset-battery/probes/n13.sh) | Resolve a global reference in the calling function's local scope | MATCH | 0 / 0 | — |
| [n14](c40-typeset-battery/probes/n14.sh) | Use a local reference to a positional argument from a nested caller | MATCH | 0 / 0 | — |
| [n15](c40-typeset-battery/probes/n15.sh) | Bind an uninitialized nameref by plain assignment | MATCH | 0 / 0 | — |
| [n16](c40-typeset-battery/probes/n16.sh) | Iterate a nameref over a list of target names | MATCH | 0 / 0 | — |
| [n17](c40-typeset-battery/probes/n17.sh) | Declare a direct self-reference at top level | MATCH | 1 / 1 | — |
| [n18](c40-typeset-battery/probes/n18.sh) | Expand both ends of a two-node cycle | MATCH | 0 / 0 | — |
| [n19](c40-typeset-battery/probes/n19.sh) | Write into a three-node cycle and list its links | MATCH | 0 / 0 | — |
| [n20](c40-typeset-battery/probes/n20.sh) | Break a cycle with unset -n and assign through the survivor | MATCH | 0 / 0 | — |
| [n21](c40-typeset-battery/probes/n21.sh) | Shadow an outer variable with a local reference to the same name | MATCH | 0 / 0 | — |
| [n22](c40-typeset-battery/probes/n22.sh) | Reject a target containing whitespace | MATCH | 1 / 1 | — |
| [n23](c40-typeset-battery/probes/n23.sh) | Try to add the nameref flag to an existing indexed array | MATCH | 0 / 0 | — |
| [n24](c40-typeset-battery/probes/n24.sh) | Supply nameref and associative flags together | MATCH | 0 / 0 | — |
| [n25](c40-typeset-battery/probes/n25.sh) | Test whether -R follows a second link | MATCH | 0 / 0 | — |
| [n26](c40-typeset-battery/probes/n26.sh) | Follow a reference to a sparse array in length and key expansions | MATCH | 0 / 0 | — |
| [n27](c40-typeset-battery/probes/n27.sh) | Assign through a nameref whose target is an invalid numeric identifier | MATCH | 0 / 0 | — |
| [n28](c40-typeset-battery/probes/n28.sh) | Change a global target through a local reference and declare -g | MATCH | 0 / 0 | — |
| [n29](c40-typeset-battery/probes/n29.sh) | Traverse a long chain beyond eight reference bindings | [DIFFERENCE](#n29-nameref-depth-warning) | 0 / 0 | stderr |
| [n30](c40-typeset-battery/probes/n30.sh) | Read a cycle in nounset mode | [DIFFERENCE](#n30-cycle-under-nounset) | 0 / 1 | stdout, stderr, status |
| [n31](c40-typeset-battery/probes/n31.sh) | Query a two-link cycle using the variable-existence test | [DIFFERENCE](#n31-existence-test-on-a-cycle) | 0 / 0 | stderr |
| [n32](c40-typeset-battery/probes/n32.sh) | Ask for indirect expansion of a name in a three-link cycle | [DIFFERENCE](#n32-indirect-expansion-on-a-cycle) | 0 / 1 | stdout, stderr, status |
| [n33](c40-typeset-battery/probes/n33.sh) | Read and write through exactly eight links | MATCH | 0 / 0 | — |
| [n34](c40-typeset-battery/probes/n34.sh) | Test existence through an acyclic chain ending at a missing name | MATCH | 0 / 0 | — |

### Readonly enforcement

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [r01](c40-typeset-battery/probes/r01.sh) | Reject ordinary reassignment and check continuation | MATCH | 0 / 0 | — |
| [r02](c40-typeset-battery/probes/r02.sh) | Lock a declaration before its first value | MATCH | 0 / 0 | — |
| [r03](c40-typeset-battery/probes/r03.sh) | Try to append to a readonly scalar as the final command | MATCH | 1 / 1 | — |
| [r04](c40-typeset-battery/probes/r04.sh) | Attempt to clear readonly with a plus option | MATCH | 0 / 0 | — |
| [r05](c40-typeset-battery/probes/r05.sh) | Process a later operand after a failed declaration | MATCH | 0 / 0 | — |
| [r06](c40-typeset-battery/probes/r06.sh) | Add lowercase and export flags to a readonly value | [DIFFERENCE](#r06-adding-lowercase-to-a-readonly-name) | 0 / 0 | stdout, stderr |
| [r07](c40-typeset-battery/probes/r07.sh) | Remove a readonly binding by name with unset -v | MATCH | 0 / 0 | — |
| [r08](c40-typeset-battery/probes/r08.sh) | Write with printf -v to a locked variable | MATCH | 0 / 0 | — |
| [r09](c40-typeset-battery/probes/r09.sh) | Read into a readonly first field and a writable second field | [DIFFERENCE](#r09-read-into-two-destinations) | 0 / 0 | stdout |
| [r10](c40-typeset-battery/probes/r10.sh) | Postincrement an integer marked readonly | MATCH | 0 / 0 | — |
| [r11](c40-typeset-battery/probes/r11.sh) | Reach readonly through an integer expression with a side effect | MATCH | 0 / 0 | — |
| [r12](c40-typeset-battery/probes/r12.sh) | Use an assignment default on a readonly empty value | MATCH | 0 / 0 | — |
| [r13](c40-typeset-battery/probes/r13.sh) | Use a readonly scalar as a loop control variable | MATCH | 0 / 0 | — |
| [r14](c40-typeset-battery/probes/r14.sh) | Try a temporary assignment before a regular builtin | MATCH | 0 / 0 | — |
| [r15](c40-typeset-battery/probes/r15.sh) | Replace one element of a readonly indexed array | MATCH | 0 / 0 | — |
| [r16](c40-typeset-battery/probes/r16.sh) | Grow a readonly indexed array by compound append | MATCH | 0 / 0 | — |
| [r17](c40-typeset-battery/probes/r17.sh) | Delete a member of a readonly associative array | [DIFFERENCE](#r17-removing-a-readonly-associative-member) | 0 / 0 | stdout, stderr |
| [r18](c40-typeset-battery/probes/r18.sh) | Set readonly via a subscripted declaration and write another index | MATCH | 0 / 0 | — |
| [r19](c40-typeset-battery/probes/r19.sh) | Assign through a reference to a locked target | MATCH | 0 / 0 | — |
| [r20](c40-typeset-battery/probes/r20.sh) | Lock the reference itself and write through it | MATCH | 0 / 0 | — |
| [r21](c40-typeset-battery/probes/r21.sh) | Apply readonly to a nameref using a later declaration | MATCH | 1 / 1 | — |
| [r22](c40-typeset-battery/probes/r22.sh) | Try to shadow a readonly global from a function | MATCH | 0 / 0 | — |
| [r23](c40-typeset-battery/probes/r23.sh) | Restore the writable global after a readonly local | MATCH | 0 / 0 | — |
| [r24](c40-typeset-battery/probes/r24.sh) | Lock a function, attempt redefinition, then invoke it | MATCH | 0 / 0 | — |
| [r25](c40-typeset-battery/probes/r25.sh) | Attempt to remove a readonly function | MATCH | 0 / 0 | — |
| [r26](c40-typeset-battery/probes/r26.sh) | Assign through a mapfile destination protected by readonly | MATCH | 0 / 0 | — |
| [r27](c40-typeset-battery/probes/r27.sh) | Write a new key to a readonly associative array | MATCH | 0 / 0 | — |
| [r28](c40-typeset-battery/probes/r28.sh) | Redeclare a readonly variable with its existing value | MATCH | 1 / 1 | — |
| [r29](c40-typeset-battery/probes/r29.sh) | Read into a single readonly destination | MATCH | 0 / 0 | — |
| [r30](c40-typeset-battery/probes/r30.sh) | Unset an entire readonly associative binding | MATCH | 0 / 0 | — |
| [r31](c40-typeset-battery/probes/r31.sh) | Delete an existing readonly indexed element | [DIFFERENCE](#r31-removing-a-readonly-indexed-member) | 0 / 0 | stdout, stderr |
| [r32](c40-typeset-battery/probes/r32.sh) | Address readonly scalar storage as element zero during unset | [DIFFERENCE](#r32-subscripted-unset-on-a-readonly-scalar) | 0 / 0 | stderr |

### Export and child environments

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [x01](c40-typeset-battery/probes/x01.sh) | Mark an existing scalar and read it from a child | MATCH | 0 / 0 | — |
| [x02](c40-typeset-battery/probes/x02.sh) | Export an unbound name, then supply a value | MATCH | 0 / 0 | — |
| [x03](c40-typeset-battery/probes/x03.sh) | Distinguish an exported empty string from an absent name | MATCH | 0 / 0 | — |
| [x04](c40-typeset-battery/probes/x04.sh) | Remove export without removing the shell value | MATCH | 1 / 1 | — |
| [x05](c40-typeset-battery/probes/x05.sh) | Clear export and replace the value in one step | MATCH | 1 / 1 | — |
| [x06](c40-typeset-battery/probes/x06.sh) | Unset and rebind a previously exported name | MATCH | 0 / 0 | — |
| [x07](c40-typeset-battery/probes/x07.sh) | Export the evaluated integer after an append | MATCH | 0 / 0 | — |
| [x08](c40-typeset-battery/probes/x08.sh) | Convert the case of an exported value before and after reassignment | MATCH | 0 / 0 | — |
| [x09](c40-typeset-battery/probes/x09.sh) | Mark an indexed array and look for element zero in the environment | MATCH | 1 / 1 | — |
| [x10](c40-typeset-battery/probes/x10.sh) | Mark an associative array with a zero key | MATCH | 1 / 1 | — |
| [x11](c40-typeset-battery/probes/x11.sh) | Convert an exported scalar to an indexed array | MATCH | 0 / 0 | — |
| [x12](c40-typeset-battery/probes/x12.sh) | Mark a target by applying export to its reference | MATCH | 1 / 1 | — |
| [x13](c40-typeset-battery/probes/x13.sh) | Combine export and nameref at creation | MATCH | 1 / 1 | — |
| [x14](c40-typeset-battery/probes/x14.sh) | Clear export on an imported environment variable | MATCH | 1 / 1 | — |
| [x15](c40-typeset-battery/probes/x15.sh) | Modify an inherited exported variable using an integer attribute | MATCH | 0 / 0 | — |
| [x16](c40-typeset-battery/probes/x16.sh) | Add export after locking a value | MATCH | 0 / 0 | — |
| [x17](c40-typeset-battery/probes/x17.sh) | Remove export from a readonly variable | MATCH | 1 / 1 | — |
| [x18](c40-typeset-battery/probes/x18.sh) | Export a local variable above an unexported global | MATCH | 1 / 1 | — |
| [x19](c40-typeset-battery/probes/x19.sh) | Clear the inherited export attribute only within a function | MATCH | 0 / 0 | — |
| [x20](c40-typeset-battery/probes/x20.sh) | Promote a global binding to exported under a local shadow | MATCH | 0 / 0 | — |
| [x21](c40-typeset-battery/probes/x21.sh) | Override an exported value for one external command | MATCH | 0 / 0 | — |
| [x22](c40-typeset-battery/probes/x22.sh) | Observe export state across a subshell boundary | MATCH | 0 / 0 | — |
| [x23](c40-typeset-battery/probes/x23.sh) | Opt out of automatic export in the declaring command | MATCH | 0 / 0 | — |
| [x24](c40-typeset-battery/probes/x24.sh) | Export embedded newline and equals bytes without quoting changes | MATCH | 0 / 0 | — |

### Declaration listings

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

| Probe | Operation | Verdict | Exit codes | Differing fields |
|---|---|---|---|---|
| [p01](c40-typeset-battery/probes/p01.sh) | List unbound, empty and nonempty scalars in explicit order | MATCH | 0 / 0 | — |
| [p02](c40-typeset-battery/probes/p02.sh) | Distinguish an unset array declaration from an initialized empty one | MATCH | 0 / 0 | — |
| [p03](c40-typeset-battery/probes/p03.sh) | Look up a missing variable between two existing operands | MATCH | 1 / 1 | — |
| [p04](c40-typeset-battery/probes/p04.sh) | Repeat an operand and stop option parsing with double dash | MATCH | 0 / 0 | — |
| [p05](c40-typeset-battery/probes/p05.sh) | Query a subscripted operand instead of the whole array | MATCH | 1 / 1 | — |
| [p06](c40-typeset-battery/probes/p06.sh) | Ask typeset to print an assignment-shaped operand | MATCH | 0 / 0 | — |
| [p07](c40-typeset-battery/probes/p07.sh) | Supply an integer filter alongside explicit noninteger names | MATCH | 0 / 0 | — |
| [p08](c40-typeset-battery/probes/p08.sh) | Request named arrays of different kinds with -pA | MATCH | 0 / 0 | — |
| [p09](c40-typeset-battery/probes/p09.sh) | Query a scalar with plus-case options and inspect the next assignment | MATCH | 0 / 0 | — |
| [p10](c40-typeset-battery/probes/p10.sh) | Compare the two spellings of the print option with an operand | MATCH | 0 / 0 | — |
| [p11](c40-typeset-battery/probes/p11.sh) | Print a scalar containing quotes, dollar, backslash and backtick | MATCH | 0 / 0 | — |
| [p12](c40-typeset-battery/probes/p12.sh) | Print a scalar containing control bytes | MATCH | 0 / 0 | — |
| [p13](c40-typeset-battery/probes/p13.sh) | Show canonical option order for a locked exported integer array | MATCH | 0 / 0 | — |
| [p14](c40-typeset-battery/probes/p14.sh) | Show case, export and readonly flags on an associative array | MATCH | 0 / 0 | — |
| [p15](c40-typeset-battery/probes/p15.sh) | Print the link and target separately | MATCH | 0 / 0 | — |
| [p16](c40-typeset-battery/probes/p16.sh) | List a reference even though it forms part of a cycle | MATCH | 0 / 0 | — |
| [p17](c40-typeset-battery/probes/p17.sh) | Show empty and unbound references | MATCH | 1 / 1 | — |
| [p18](c40-typeset-battery/probes/p18.sh) | Print indexed values with holes and embedded newlines | MATCH | 0 / 0 | — |
| [p19](c40-typeset-battery/probes/p19.sh) | Quote associative keys and values containing special characters | MATCH | 0 / 0 | — |
| [p20](c40-typeset-battery/probes/p20.sh) | Show the order of several associative entries | MATCH | 0 / 0 | — |
| [p21](c40-typeset-battery/probes/p21.sh) | List only lowercase bindings without naming operands | MATCH | 0 / 0 | — |
| [p22](c40-typeset-battery/probes/p22.sh) | List uppercase scalars and arrays without naming operands | MATCH | 0 / 0 | — |
| [p23](c40-typeset-battery/probes/p23.sh) | Enumerate namerefs including one with no target | MATCH | 0 / 0 | — |
| [p24](c40-typeset-battery/probes/p24.sh) | Check which integer bindings a no-operand listing selects | MATCH | 0 / 0 | — |
| [p25](c40-typeset-battery/probes/p25.sh) | Select exported readonly bindings with two filter flags | MATCH | 0 / 0 | — |
| [p26](c40-typeset-battery/probes/p26.sh) | Compare indexed and associative listing filters | MATCH | 0 / 0 | — |
| [p27](c40-typeset-battery/probes/p27.sh) | List a namespace with no attribute filter | MATCH | 0 / 0 | — |
| [p28](c40-typeset-battery/probes/p28.sh) | List names using plus-p without operands | MATCH | 0 / 0 | — |
| [p29](c40-typeset-battery/probes/p29.sh) | Query a global value from beneath a local shadow with -gp | MATCH | 0 / 0 | — |
| [p30](c40-typeset-battery/probes/p30.sh) | Print an exported readonly function name and its flags | MATCH | 0 / 0 | — |
| [p31](c40-typeset-battery/probes/p31.sh) | Treat an option-like string after double dash as a name | MATCH | 1 / 1 | — |
| [p32](c40-typeset-battery/probes/p32.sh) | Reuse a printed declaration after unsetting the original | MATCH | 0 / 0 | — |
