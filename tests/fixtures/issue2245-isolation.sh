# Fork-copy isolation, GNU subst.c:7143 command_substitute.
v=parent
a=([3]=three)
declare -A m=([key]=old)
declare -n ref=v
gone=present
f() { echo original; }
alias demo='echo old'
set -- one two
here=$PWD
mask=$(umask)
exec 8>/dev/null
out=$(
    ref=child
    a[3]=changed
    m[key]=new
    unset gone
    fresh=value
    export v
    readonly ro=locked
    declare -i number=3+4
    f() { echo replaced; }
    alias demo='echo new'
    set -- inner
    set -f
    trap ':' USR1
    cd /
    umask 077
    exec 8>&-
    nested=$(v=grandchild; echo "$v")
    printf '%s\n' "$v ${a[3]} ${m[key]} ${gone-unset} $fresh $ro $number $1 $nested"
    f
    alias demo
    typeset -p v
)
printf '%s\n' "$out" "$v ${a[3]} ${m[key]} $gone ${fresh-unset} ${ro-unset} ${number-unset} $*"
f
alias demo
typeset -p v
[[ $PWD == "$here" && $(umask) == "$mask" && $- != *f* ]] && echo state-ok
trap -p USR1
echo test >&8 && echo fd-ok
exec 8>&-
g() { local v=local; echo "$( ((i+=1)); v=inner; echo "$v $i" ) $v $i"; }
i=2
g
echo "$v $i"
jobs -p
