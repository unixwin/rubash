# Pattern removal release comparison for #4649

The remaining speedup is in bracket discovery. Main already handles the
original 40,000-character script quickly after #5149. The measurements
below do not establish a speedup for that script.

Both Linux x86-64 builds used Rust 1.99.1 and
`cargo build --locked --release --bin rubash` in separate worktrees.
The baseline was `7176e03080a637cdda1fd5b02d37b678e5f22751`.
The candidate was `67dd2f97a5f07291d70bb2278bfb9e0c07b30a47`,
the same baseline plus the six files from #4671.

For each row, save the unmodified raw script from the corresponding test
in `tests/issues_4600_4799/issue4649_pattern_removal_perf.rs` to a file.
Run each binary as a fresh process with that file as its only argument
and the indicated `LC_ALL`. Pin both to the same CPU, run one at a time
and alternate AB and BA for six pairs. Measure wall time from process
launch through exit, including script setup. The host also ran unrelated
tests, so small timing differences are inconclusive.

| Script | Locale | Main median (ms) | PR median (ms) |
| --- | --- | ---: | ---: |
| 40,000 characters, all 13 outputs | C | 17.26 | 18.03 |
| 40,000 characters, all 13 outputs | C.UTF-8 | 18.27 | 16.91 |
| 15,000 unclosed brackets | C | 3033.84 | 12.65 |
| 8,000 malformed POSIX members per kind | C | 915.18 | 25.17 |

All 48 runs exited successfully. The large-script stdout matched the
vendored GNU Bash 5.3.20 build in both locales. The two malformed-pattern
scripts matched the exact expected outputs in their regression tests.

## Wall times in milliseconds, in round order

| Script | Build | 1 | 2 | 3 | 4 | 5 | 6 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 40k C | baseline | 27.555 | 19.033 | 18.102 | 15.446 | 16.142 | 16.409 |
| 40k C | candidate | 21.898 | 18.507 | 16.468 | 17.559 | 19.499 | 15.798 |
| 40k C.UTF-8 | baseline | 24.644 | 17.722 | 17.017 | 17.739 | 23.415 | 18.801 |
| 40k C.UTF-8 | candidate | 16.210 | 15.997 | 16.895 | 22.327 | 16.933 | 16.940 |
| Unclosed | baseline | 3533.055 | 4426.328 | 3095.276 | 2972.407 | 2560.065 | 2254.278 |
| Unclosed | candidate | 29.884 | 10.694 | 13.660 | 27.644 | 11.631 | 10.090 |
| POSIX | baseline | 856.553 | 861.884 | 1000.816 | 865.488 | 964.876 | 1317.016 |
| POSIX | candidate | 25.035 | 23.429 | 31.365 | 22.738 | 27.437 | 25.311 |
