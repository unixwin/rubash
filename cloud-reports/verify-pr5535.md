# PR #5535 · shopt listing performance

**FAIL** on behavior preservation. With inherited extdebug a named query changed the final script status from 0 to 1. Failed writes also changed stderr. The speedup itself reproduced. All eight targeted workloads improved, from 1.76× for enabled reusable listings to 8.59× for disabled listings. Plain listing fell from 68.612 to 11.275 ms per 500 calls. The separate -o control rose from 42.842 to 44.676 ms (about 4.3%). Its sample ranges overlap substantially. These runs cannot establish a persistent control regression. File and capture times were especially variable. All 19 initial comparisons matched. The additional probes below exposed the regressions.

## Additional checks that changed the verdict

The requested remote branch already contained a [previous report](verify-pr5535-prior.md) when the initial push was rejected. I preserved that work and used its two findings to design [edges.py](verify-pr5535/edges.py). All measurements below are from rerunning my own binaries. Run `python3 cloud-reports/verify-pr5535/edges.py /tmp/mb /tmp/pb` with main and head respectively.

With BASHOPTS=extdebug in the environment, set three positional arguments, query cmdhist or dotglob, replace the arguments with final, then disable extdebug. Head retained the earlier arguments. Main showed final. The named query now invokes latch_extdebug_bash_argv before returning. Both a no-op and a bare query agreed across revisions, isolating the change to the named path in these cases.

On /dev/full the single buffer reduced 762 diagnostics to one. That may be useful, but it changes observable stderr. The final two rows show stdout, the repeated stderr line, repetition count and exit status. Other rows give (stdout, stderr, status).

```
shopt -q cmdhist [[ ${BASH_ARGV[0]} == final ]] /tmp/mb (b'', b'', 0)
shopt -q cmdhist [[ ${BASH_ARGV[0]} == final ]] /tmp/pb (b'', b'', 1)
shopt -q cmdhist declare -p BASH_ARGV /tmp/mb (b'declare -a BASH_ARGV=([0]="final")\n', b'', 0)
shopt -q cmdhist declare -p BASH_ARGV /tmp/pb (b'declare -a BASH_ARGV=([0]="three" [1]="two" [2]="one")\n', b'', 0)
: [[ ${BASH_ARGV[0]} == final ]] /tmp/mb (b'', b'', 0)
: [[ ${BASH_ARGV[0]} == final ]] /tmp/pb (b'', b'', 0)
: declare -p BASH_ARGV /tmp/mb (b'declare -a BASH_ARGV=([0]="final")\n', b'', 0)
: declare -p BASH_ARGV /tmp/pb (b'declare -a BASH_ARGV=([0]="final")\n', b'', 0)
shopt -q [[ ${BASH_ARGV[0]} == final ]] /tmp/mb (b'', b'', 1)
shopt -q [[ ${BASH_ARGV[0]} == final ]] /tmp/pb (b'', b'', 1)
shopt -q declare -p BASH_ARGV /tmp/mb (b'declare -a BASH_ARGV=([0]="three" [1]="two" [2]="one")\n', b'', 0)
shopt -q declare -p BASH_ARGV /tmp/pb (b'declare -a BASH_ARGV=([0]="three" [1]="two" [2]="one")\n', b'', 0)
shopt -q dotglob [[ ${BASH_ARGV[0]} == final ]] /tmp/mb (b'', b'', 0)
shopt -q dotglob [[ ${BASH_ARGV[0]} == final ]] /tmp/pb (b'', b'', 1)
shopt -q dotglob declare -p BASH_ARGV /tmp/mb (b'declare -a BASH_ARGV=([0]="final")\n', b'', 0)
shopt -q dotglob declare -p BASH_ARGV /tmp/pb (b'declare -a BASH_ARGV=([0]="three" [1]="two" [2]="one")\n', b'', 0)
/tmp/mb b'' b's.sh: line 1: shopt: write error: No space left on device\n' x 762 1
/tmp/pb b'' b's.sh: line 1: shopt: write error: No space left on device\n' x 1 1
```

## Revisions and method

I reviewed the description and full three-file diff before testing. Current main was `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. Its release build stamped `8c4cb3720` during compilation. I verified the sole difference from main was cloud-reports/verify-pr5529/probe.py. The other build was fetched pull/5535/head `f7e2f733cecf712a62ffed775bdaa300edb99561`. The snapshots diverged at `ae6bab4bb`. Main had no intervening changes in the shopt directory or option_builtins.rs, though changes elsewhere could affect timings.

In separate checkouts build with `cargo build --offline --locked --release --bin rubash` (Linux x86_64, rustc 1.101.0, repository release profile). After compilation run `python3 cloud-reports/verify-pr5535/bench.py /absolute/main /absolute/head`. No system shell comparison.

[bench.py](verify-pr5535/bench.py) measures elapsed wall time with perf_counter_ns including process startup, script parsing and loop overhead. Each workload gets one discarded pair then nine timed pairs alternating which binary runs first. Each timed script exited zero with empty stdout and stderr. The shopt rows redirect each call to /dev/null. Truncate replaces a regular file on each call and checks the final bytes against the first main run. Capture assigns command substitution to a variable and checks it is nonempty each iteration.

## Median elapsed milliseconds

| Workload | Calls | Main | Head | Main / head |
|---|---:|---:|---:|---:|
| shopt | 500 | 68.612 | 11.275 | 6.09× |
| shopt -p | 500 | 29.616 | 8.678 | 3.41× |
| shopt -s | 500 | 17.797 | 7.883 | 2.26× |
| shopt -u | 500 | 63.687 | 7.414 | 8.59× |
| shopt -sp | 500 | 20.899 | 11.863 | 1.76× |
| shopt -up | 500 | 40.786 | 10.182 | 4.01× |
| shopt -o | 500 | 42.842 | 44.676 | 0.96× |
| truncate | 500 | 683.026 | 253.117 | 2.70× |
| capture | 200 | 93.346 | 48.678 | 1.92× |

## Tests and neighboring behavior

No standalone test file changed. The modified src/builtins/shopt/support.rs contains two inline tests for default bits and the sorted table fitting in u64. Both ran under `cargo test --offline --lib shopt`. The other changed files (src/builtins/shopt/mod.rs and src/executor/option_builtins.rs) contain no direct test cases. The filtered test names matched exactly.

| Scope | Main passed / failed | Head passed / failed |
|---|---:|---:|
| support.rs (included below) | 2 / 0 | 2 / 0 |
| Full shopt filter | 22 / 0 | 22 / 0 |

Split flags, descriptor duplication, function arguments and the end-of-options marker retained identical results. The parent query after changing nullglob in a subshell still returned 1. Disabling shopt preserved the diagnostic and status 1. The bare -q path calls latch_extdebug_bash_argv twice. Initialization guards against repeating the work, and the debug frame probe matched. The duplicate call appears redundant.

The script compares full stdout, stderr and status directly. Below each pair shows main then head as (stdout length, SHA-256 prefix, stderr bytes, status).

```
shopt equal (1465, '03dc19e6ba59', b'', 0) (1465, '03dc19e6ba59', b'', 0)
shopt -p equal (1247, '74ed3affa71e', b'', 0) (1247, '74ed3affa71e', b'', 0)
shopt -s equal (312, 'ecb23a21940c', b'', 0) (312, 'ecb23a21940c', b'', 0)
shopt -u equal (1153, '2e9bd5ef9fe2', b'', 0) (1153, '2e9bd5ef9fe2', b'', 0)
shopt -sp equal (293, 'd9a71f0f4b30', b'', 0) (293, 'd9a71f0f4b30', b'', 0)
shopt -up equal (954, 'ffd0404ffdd4', b'', 0) (954, 'ffd0404ffdd4', b'', 0)
shopt -o equal (542, '7335fe7bb2d1', b'', 0) (542, '7335fe7bb2d1', b'', 0)
shopt -q equal (0, 'e3b0c44298fc', b'', 0) (0, 'e3b0c44298fc', b'', 0)
shopt -pu equal (954, 'ffd0404ffdd4', b'', 0) (954, 'ffd0404ffdd4', b'', 0)
shopt -ps equal (293, 'd9a71f0f4b30', b'', 0) (293, 'd9a71f0f4b30', b'', 0)
split flags equal (954, 'ffd0404ffdd4', b'', 0) (954, 'ffd0404ffdd4', b'', 0)
subshell isolation equal (336, '51e5c7f862f1', b'', 1) (336, '51e5c7f862f1', b'', 1)
disabled builtin equal (0, 'e3b0c44298fc', b's.sh: line 1: builtin: shopt: not a shell builtin\n', 1) (0, 'e3b0c44298fc', b's.sh: line 1: builtin: shopt: not a shell builtin\n', 1)
fd duplication equal (1247, '74ed3affa71e', b'', 0) (1247, '74ed3affa71e', b'', 0)
function arguments equal (4, 'eabdbeccaaa8', b'', 0) (4, 'eabdbeccaaa8', b'', 0)
debug frame equal (70, '254b3db2acbe', b'', 0) (70, '254b3db2acbe', b'', 0)
capture bytes equal (1464, 'a34899f4bb08', b'', 0) (1464, 'a34899f4bb08', b'', 0)
changed state equal (1247, 'da6e86c755e3', b'', 0) (1247, 'da6e86c755e3', b'', 0)
end options equal (1465, '03dc19e6ba59', b'', 0) (1465, '03dc19e6ba59', b'', 0)
```

## Individual elapsed times in ms

Each heading is followed by main then head in run order.

```
shopt
147.661814 420.481734 209.677696 61.771103 68.612231 58.502714 52.275304 53.568548 72.719337
19.252943 47.381378 16.662438 11.274737 7.404650 9.655120 8.059509 7.800668 18.647418
shopt -p
44.306673 27.646988 30.299385 30.070682 25.450302 27.838011 29.615647 27.710678 30.007750
8.225770 7.446703 12.168108 8.678265 7.754148 9.191170 8.887431 9.972942 6.742900
shopt -s
16.939420 20.283112 15.942383 15.683211 18.833783 22.807728 17.797317 16.860902 22.107020
7.248754 8.740139 13.472410 7.082263 8.182166 8.082144 7.883014 7.206991 6.629800
shopt -u
54.560676 68.670219 45.501275 47.551833 65.888906 64.095215 63.687019 46.463238 139.999017
6.817073 19.454731 10.337703 8.028173 6.900338 10.665338 6.253671 6.327543 7.414415
shopt -sp
20.898703 18.636345 17.914744 15.461186 66.046884 55.553676 206.629923 186.213388 19.954977
8.325592 11.279015 8.974022 11.863449 35.179576 44.400761 50.842366 55.616361 9.614521
shopt -up
26.016443 29.589843 35.850540 54.342617 41.328578 41.528711 84.050172 36.671070 40.785598
13.193023 8.481523 10.747993 6.892447 10.181848 8.168540 8.659833 12.846384 11.618638
shopt -o
53.232068 43.699356 39.910535 46.499092 37.991666 35.169921 42.842031 48.491583 37.154661
58.662855 53.301963 44.988619 39.884056 42.773292 44.676197 51.961998 32.954694 40.394266
truncate
770.148099 1516.937986 683.025673 620.066445 407.735676 575.978901 609.872254 910.344336 729.812175
632.825406 230.661210 359.090230 243.312640 208.582088 253.116571 132.201216 367.509084 283.494821
capture
158.871116 168.655533 275.141026 93.345760 52.380931 67.495149 137.983254 73.249480 64.899325
48.678481 53.954680 87.553271 68.527789 50.051957 38.069578 44.862455 20.696488 25.828003
```
