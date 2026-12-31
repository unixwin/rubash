x='a/a.b'
a=(A 'b c' a)
p='*a'
b=("$(printf '%s\n' $(printf '%s\n' ${x} "${#a[*]}") "${x/%[ab]/X}")" "${x/$p/<&>}")
printf '%s\n' "${#b[@]}" "${b[@]}"
