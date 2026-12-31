x=''
set -- A 'ab c' a
a=('' 'a*' 'a:a')
cat <(cat <(printf '[%s]' a"$(cat <(printf '%s:' "${v:-${x/[ab]/<&>}}" "${#@}"))"R "${x/%?/X}" "${a[@]/%?/X}"))
