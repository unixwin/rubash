x='aba'
r=x
n=3
set -- d/[!b]*.?xt "${!r}" d/${u:-?[12]}* $((${#x} * (n ^ 5)))
printf '%s\n' "$#" "$@"
