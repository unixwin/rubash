x='a:b:c'
r=x
b=("$(printf '%s\n' "${x/%[ab]/<&>}" "${!r}")" d/a*.?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
