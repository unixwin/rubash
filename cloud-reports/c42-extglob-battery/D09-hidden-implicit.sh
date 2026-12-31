shopt -s extglob
: >.c >.h >c >h
set -- @(c|h|.c)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
