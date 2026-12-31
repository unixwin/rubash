g='*'
shopt -s nullglob
a=(A 'b c' a)
n=1
b=(d/$g.* d/*/a' '** ${a[$((n))%3]})
printf '%s\n' "${#b[@]}" "${b[@]}"
