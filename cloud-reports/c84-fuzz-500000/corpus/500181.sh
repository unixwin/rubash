shopt -s dotglob
g='?'
x=''
r=x
a=('' 'a*' 'a:a')
b=(d/$g.txt ${!r} $((${#a[*]} + 1)))
printf '%s\n' "${#b[@]}" "${b[@]}"
