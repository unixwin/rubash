//! Regression pins for rubash#2245 — the in-process fork copy behind
//! command substitution (`ShellState::clone`) is copy-on-write per store
//! instead of a deep copy of every variable, function, alias, trap and
//! array on every `$( )`.
//!
//! GNU runs the substitution body in a forked child (subst.c:7143
//! `command_substitute`; `( )` likewise, execute_cmd.c:1576
//! `execute_in_subshell`), so the kernel's copy-on-write pages give the
//! child a private copy of every table that it pays for only when it
//! writes, and nothing the child does is ever visible to the parent.
//! rubash now shares the stores between parent and child and copies on
//! the first write (the typed variable store copies only the written
//! cell into a private layer). These pins hold the observable contract
//! that change must not move: every mutation made inside a fork-shaped
//! child — scalars, indexed and associative arrays, unset, functions,
//! aliases, traps, shell options, cwd, umask, fds, positional
//! parameters, readonly/export/integer/nameref attributes, locals,
//! nested substitutions, pipeline elements, `( )`, process substitution,
//! and a 300-variable / 40-function / 500-element table — stays in the
//! child, while the child still reads everything it inherited.
//!
//! Both scripts and their expected output were measured against GNU
//! bash 5.3.20 (owner-compiled oracle, `wsl /usr/local/bin/bash` on a
//! script file) on 2026-12-03; the pre-change rubash (acc2eab74) matched
//! byte-for-byte, so the battery is the isolation baseline the COW
//! change has to keep.

use std::process::{Command, Stdio};

fn run_script(tag: &str, script: &str) -> (String, String, Option<i32>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "rubash-issue2245-{tag}-{}-{}.sh",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, script).expect("write probe script");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

/// Every face mutates shell state inside a fork-shaped child and the
/// parent prints what it still sees afterwards.
const BATTERY: &str = r##"# rubash#2245 fork-copy isolation battery: every face mutates shell state
# inside a fork-shaped child and the parent prints what it still sees.
shopt -s expand_aliases
s=parent; a=(p0 p1 p2); declare -A m=([k]=parent); u=keep; u2=keep2
declare -i n=5; r=ro; readonly r; e=exp; export e; target=t0; declare -n nr=target
f() { echo parent-f; }
h() { echo parent-h; }
alias al='echo parent-alias'
set -- P1 P2 P3
trap 'echo parent-int' INT
trap 'echo parent-exit' EXIT

echo "== scalar/array/assoc/unset/fresh"
out=$(s=child; a[1]=c1; a+=(c3); unset 'a[0]'; m[k]=child; m[new]=x; unset u; fresh=child; echo "child s=$s a=${a[*]} m=${m[k]}/${m[new]} u=${u-unset} fresh=$fresh")
echo "$out"
echo "parent s=$s a=${a[*]} #a=${#a[@]} m=${m[k]}/${m[new]-unset} u=${u-unset} fresh=${fresh-unset}"

echo "== functions"
out=$(f() { echo child-f; }; g() { echo child-g; }; unset -f h; f; g; declare -F h >/dev/null || echo "child h gone")
echo "$out"
f; h; declare -F g >/dev/null || echo "parent g absent"

echo "== aliases"
out=$(alias al2='echo child-al2'; unalias al; alias al >/dev/null 2>&1 || echo "child al gone")
echo "$out"
al
alias al2 >/dev/null 2>&1 || echo "parent al2 absent"

echo "== traps"
out=$(trap 'echo child-int' INT; trap -p INT)
echo "$out"
trap -p INT
out=$(trap 'echo child-exit' EXIT; echo body)
echo "$out"

echo "== options"
out=$(set -f; set -o noclobber; shopt -s nullglob; echo child-set)
echo "$out"
case $- in *f*) echo "noglob leaked" ;; *) echo "noglob isolated" ;; esac
[ -o noclobber ] && echo "noclobber leaked" || echo "noclobber isolated"
shopt -q nullglob && echo "nullglob leaked" || echo "nullglob isolated"

echo "== cd/umask/fd"
here=$PWD; um=$(umask)
out=$(cd / && umask 077 && exec 7>/dev/null && echo "child $(umask)")
echo "$out"
[ "$PWD" = "$here" ] && echo "pwd isolated" || echo "pwd leaked"
[ "$(umask)" = "$um" ] && echo "umask isolated" || echo "umask leaked"
{ : >&7; } 2>/dev/null && echo "fd7 leaked" || echo "fd7 isolated"

echo "== positional"
out=$(set -- C1; echo "child $#:$1")
echo "$out"
out=$(shift 2; echo "child-shift $#:$1")
echo "$out"
echo "parent $#:$1:$3"

echo "== readonly/export/integer/nameref"
out=$(readonly newro=c; declare +x e; export newexp=1; n+=10; nr=via-ref; echo "child r=$r n=$n target=$target"; declare -p e; { r=changed; } 2>/dev/null; echo "child survived readonly assignment")
echo "$out"
newro=p; echo "parent r=$r newro=$newro newexp=${newexp-unset}"
declare -p e
n=2+3; echo "parent n=$n target=$target nr=$nr"
out=$(declare +i n; n=1+1; echo "child n=$n")
echo "$out"
n=3+4; echo "parent n=$n"

echo "== locals"
lf() {
  local lv=outer
  local out
  out=$(lv=inner; local lx=1; echo "child lv=$lv lx=$lx")
  echo "$out parent lv=$lv lx=${lx-unset}"
}
lf
echo "after lf lv=${lv-unset}"

echo "== nested"
out=$(s=outer; inner=$(s=inner; a[2]=inner2; f() { echo L2-f; }; f; echo "$s ${a[2]}"); echo "$inner|$s ${a[2]}"; f)
echo "$out"
echo "parent $s ${a[2]}"
f
out=$(x1=$(x2=$(s=deep; echo "$s"); echo "$x2+${s}"); echo "$x1+${s}")
echo "$out"

echo "== arith/underscore"
out=$( (( k = 42 )); echo "child k=$k")
echo "$out parent k=${k-unset}"
out=$(: child-arg; echo "inner _=$_")
echo "$out"

echo "== pipeline/subshell/procsub"
: | { s=pipe; a[0]=pipe0; }
echo "after pipe s=$s a0=${a[0]}"
(s=sub; a[0]=sub0; f() { echo sub-f; }; unset u2; cd /)
echo "after subshell s=$s a0=${a[0]} u2=${u2-unset} pwd-same=$([ "$PWD" = "$here" ] && echo yes)"
f
read -r line < <(s=procsub; echo "procsub-out")
echo "$line s=$s"

echo "== read-only comsub shapes"
for v in s n e; do x=$(typeset -p $v); echo "$x"; done

echo "== scale"
for i in {1..300}; do printf -v "big$i" '%s' "v$i"; done
for i in {1..40}; do eval "bf$i() { echo bf$i; }"; done
big_arr=({1..500})
out=$(for i in {1..100}; do printf -v "big$i" '%s' "child$i"; done; big_arr[250]=x; unset 'big_arr[0]'; unset -f bf1; echo "$big1 $big100 $big300 ${big_arr[250]} ${#big_arr[@]}")
echo "$out"
echo "$big1 $big100 $big300 ${big_arr[250]} ${#big_arr[@]}"
bf1
out=$(big7=seven; echo "$big7 $(big7=eight; echo "$big7 $big8") $big8")
echo "$out $big7"
"##;

/// GNU bash 5.3.20 output for `BATTERY` (stderr empty, exit 0).
const BATTERY_EXPECTED: &str = r##"== scalar/array/assoc/unset/fresh
child s=child a=c1 p2 c3 m=child/x u=unset fresh=child
parent s=parent a=p0 p1 p2 #a=3 m=parent/unset u=keep fresh=unset
== functions
child-f
child-g
child h gone
parent-f
parent-h
parent g absent
== aliases
child al gone
parent-alias
parent al2 absent
== traps
trap -- 'echo child-int' SIGINT
trap -- 'echo parent-int' SIGINT
body
child-exit
== options
child-set
noglob isolated
noclobber isolated
nullglob isolated
== cd/umask/fd
child 0077
pwd isolated
umask isolated
fd7 isolated
== positional
child 1:C1
child-shift 1:P3
parent 3:P1:P3
== readonly/export/integer/nameref
child r=ro n=15 target=via-ref
declare -- e="exp"
parent r=ro newro=p newexp=unset
declare -x e="exp"
parent n=5 target=t0 nr=t0
child n=1+1
parent n=7
== locals
child lv=inner lx=1 parent lv=outer lx=unset
after lf lv=unset
== nested
L2-f
inner inner2|outer p2
parent-f
parent parent p2
parent-f
deep+parent+parent
== arith/underscore
child k=42 parent k=unset
inner _=child-arg
== pipeline/subshell/procsub
after pipe s=parent a0=p0
after subshell s=parent a0=p0 u2=keep2 pwd-same=yes
parent-f
procsub-out s=parent
== read-only comsub shapes
declare -- s="parent"
declare -i n="7"
declare -x e="exp"
== scale
child1 child100 v300 x 499
v1 v100 v300 251 500
bf1
seven eight v8 v8 v7
parent-exit
"##;

/// Nested substitutions three levels deep (each level reads what it
/// inherited, then mutates), substitutions in a loop, the rubash#2229
/// `producer | while read` + `$(typeset -p)` shape, and recursion
/// through a function that substitutes itself.
const NESTED: &str = r##"# rubash#2245 nested fork-copy isolation: each level reads what it
# inherited, then mutates; every enclosing level must be unaffected.
v=top; arr=(t0 t1); declare -A as=([k]=top)
f() { echo "f@top"; }
out=$(
  v=L1; arr[1]=L1; as[k]=L1; f() { echo "f@L1"; }
  echo "L1 sees v=$v arr=${arr[*]} as=${as[k]}"
  out2=$(
    echo "L2 inherits v=$v arr=${arr[*]} as=${as[k]} $(f)"
    v=L2; arr+=(L2); unset 'as[k]'; as[n]=L2
    out3=$(
      echo "L3 inherits v=$v arr=${arr[*]} as=${as[k]-unset}/${as[n]} $(f)"
      v=L3; unset arr; f() { echo "f@L3"; }
      echo "L3 own v=$v arr=${arr[*]-unset} $(f)"
    )
    echo "$out3"
    echo "L2 after v=$v arr=${arr[*]} as=${as[k]-unset}/${as[n]} $(f)"
  )
  echo "$out2"
  echo "L1 after v=$v arr=${arr[*]} as=${as[k]}/${as[n]-unset} $(f)"
)
echo "$out"
echo "top after v=$v arr=${arr[*]} as=${as[k]}/${as[n]-unset} $(f)"

count=0
for i in 1 2 3 4 5; do
  r=$(count=$((count + 100)); tick=$i; echo "$count:$tick")
  count=$((count + 1))
  echo "round $i child=$r parent=$count tick=${tick-unset}"
done

for i in {1..20}; do declare "w$i=val$i"; done
declare -i w5=5
printf '%s\n' w3 w5 w20 | while read -r var; do
  decl=$(typeset -p "$var"; w3=clobbered)
  echo "$decl"
done
echo "w3=$w3"

g() {
  local depth=$1 mine="g$1"
  if (( depth < 4 )); then
    inner=$(g $((depth + 1)); mine=clobbered-$depth)
    echo "depth $depth mine=$mine <- [$inner]"
  else
    echo "leaf mine=$mine"
  fi
}
g 1
echo "after g mine=${mine-unset} depth=${depth-unset}"
"##;

/// GNU bash 5.3.20 output for `NESTED` (stderr empty, exit 0).
const NESTED_EXPECTED: &str = r##"L1 sees v=L1 arr=t0 L1 as=L1
L2 inherits v=L1 arr=t0 L1 as=L1 f@L1
L3 inherits v=L2 arr=t0 L1 L2 as=unset/L2 f@L1
L3 own v=L3 arr=unset f@L3
L2 after v=L2 arr=t0 L1 L2 as=unset/L2 f@L1
L1 after v=L1 arr=t0 L1 as=L1/unset f@L1
top after v=top arr=t0 t1 as=top/unset f@top
round 1 child=100:1 parent=1 tick=unset
round 2 child=101:2 parent=2 tick=unset
round 3 child=102:3 parent=3 tick=unset
round 4 child=103:4 parent=4 tick=unset
round 5 child=104:5 parent=5 tick=unset
declare -- w3="val3"
declare -i w5="5"
declare -- w20="val20"
w3=val3
depth 1 mine=g1 <- [depth 2 mine=g2 <- [depth 3 mine=g3 <- [leaf mine=g4]]]
after g mine=unset depth=unset
"##;

#[test]
fn issue2245_fork_copy_isolation_battery_matches_gnu() {
    let (stdout, stderr, status) = run_script("battery", BATTERY);
    assert_eq!(stdout, BATTERY_EXPECTED, "stderr:\n{stderr}");
    assert_eq!(stderr, "");
    assert_eq!(status, Some(0));
}

#[test]
fn issue2245_nested_comsub_mutation_isolation_matches_gnu() {
    let (stdout, stderr, status) = run_script("nested", NESTED);
    assert_eq!(stdout, NESTED_EXPECTED, "stderr:\n{stderr}");
    assert_eq!(stderr, "");
    assert_eq!(status, Some(0));
}
