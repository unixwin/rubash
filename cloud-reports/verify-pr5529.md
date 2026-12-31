# PR #5529 · Function here-documents

**PASS** for the reported printing and replay defect. All eight targeted probes reproduced a problem on main. Head preserved literal text and delimiter quoting, emitted even the empty terminator, retained both descriptors in order, stripped leading tabs, and placed the background operator before the body. Replay is the strongest check. Main returned success while dropping the output and warning about EOF. Head evaluated the saved definition and expanded the later value of v to produce [42]. All five neighboring cases matched byte for byte.

## Scope and reproduction

I read the description and merge-base diff before testing. I fetched pull/5529/head and compared separate checkouts of current main `305f14c0d43e6380fdd6825da6b3515f0367f0a2` and head `a159fde5d6d7268ae5437d0fbece6891b1304a15`. They diverged at `ae6bab4bb`, so this measures the actual snapshots including intervening main changes. No system shell served as an oracle. This does not assess the known pipeline or child-import limitations.

Build each with `cargo build --offline --locked --bin rubash` (rustc 1.101.0, Linux x86_64). Save each debug binary separately. With both commits fetched, run from the report branch for each absolute binary path.

```sh
python3 cloud-reports/verify-pr5529/probe.py "$binary"
sh cloud-reports/verify-pr5529/test.sh "$binary"
```

## Changed tests

The only touched test file, `tests/heredoc_function_definition_print.rs`, is absent on main. The runner compiles the unchanged PR file with rustc --test against each executable. Every named case failed on main and passed on head.

| Revision | Passed | Failed | Ignored |
|---|---:|---:|---:|
| main | 0 | 14 | 0 |
| head | 14 | 0 | 0 |

## Exact observations

Each tuple is (stdout bytes, stderr bytes, exit status) in Python literal syntax. The labels map directly to the script sources in [probe.py](verify-pr5529/probe.py). Each runs as s.sh in a fresh directory.

```
literal
  main (b'f () \n{ \n    cat\n} <<END\n', b'', 0)
  head (b"f () \n{ \n    cat\n} <<'END'\n$v *\nEND\n\n", b'', 0)

expanded replay
  main (b'', b"s.sh: line 7: warning: here-document at line 7 delimited by end-of-file (wanted `D')\n", 0)
  head (b'[42]\n', b'', 0)

type empty
  main (b'f is a function\nf () \n{ \n    :\n} <<STOP\n', b'', 0)
  head (b'f is a function\nf () \n{ \n    :\n} <<STOP\nSTOP\n\n', b'', 0)

two descriptors
  main (b'f () \n{ \n    :\n} 4<<A 6<<B\n', b'', 0)
  head (b"f () \n{ \n    :\n} 4<<A 6<<'B'\nfirst\nA\n$second\nB\n\n", b'', 0)

listing
  main (b'f () \n{ \n    :\n} <<end here\n', b'', 0)
  head (b"f () \n{ \n    :\n} <<'end here'\nline\nend here\n\n", b'', 0)

tab strip
  main (b'f () \n{ \n    cat\n} <<-TAG\n', b'', 0)
  head (b'f () \n{ \n    cat\n} <<-TAG\none\ntwo\nTAG\n\n', b'', 0)

background
  main (b'f () \n{ \n    cat <<D\ndata\nD\n & wait\n}\n', b'', 0)
  head (b'f () \n{ \n    cat <<D &\ndata\nD\n  wait\n}\n', b'', 0)

apostrophe
  main (b'f () \n{ \n    :\n} <<it\x17s\n', b'', 0)
  head (b"f () \n{ \n    :\n} <<'it'\\''s'\ntext\nit's\n\n", b'', 0)

neighbor here string
  main (b"f () \n{ \n    cat\n} <<< 'hot tea'\nhot tea\n", b'', 0)
  head (b"f () \n{ \n    cat\n} <<< 'hot tea'\nhot tea\n", b'', 0)

neighbor fd close
  main (b'f () \n{ \n    echo ok\n} 7>&-\nok\n', b'', 0)
  head (b'f () \n{ \n    echo ok\n} 7>&-\nok\n', b'', 0)

neighbor redefine
  main (b'f () \n{ \n    echo new\n}\nnew\n', b'', 0)
  head (b'f () \n{ \n    echo new\n}\nnew\n', b'', 0)

neighbor loop
  main (b'f () \n{ \n    for i in a b;\n    do\n        echo $i;\n    done\n}\na\nb\n', b'', 0)
  head (b'f () \n{ \n    for i in a b;\n    do\n        echo $i;\n    done\n}\na\nb\n', b'', 0)

neighbor inner document
  main (b'f () \n{ \n    { \n        cat <<D\ninner\nD\n\n        echo ok\n    } & wait\n}\n', b'', 0)
  head (b'f () \n{ \n    { \n        cat <<D\ninner\nD\n\n        echo ok\n    } & wait\n}\n', b'', 0)

```
