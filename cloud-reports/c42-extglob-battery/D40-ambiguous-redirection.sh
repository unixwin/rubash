shopt -s extglob
: >out.a >out.b
printf 'hello' >out.@(a|b)
printf '%s\n' "$?"
