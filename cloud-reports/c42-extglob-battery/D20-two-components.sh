shopt -s extglob
mkdir lib bin doc
: >lib/l.c >lib/l.h >bin/b.c >bin/b.o >doc/x.c
set -- @(lib|bin)/*.@(c|h)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
