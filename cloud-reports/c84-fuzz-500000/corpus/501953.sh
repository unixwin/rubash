g='[!x]*'
x='aba'
shopt -s nocaseglob
a=('' 'a*' 'a:a')
b=("${v:-d/*/$g.*}" "${x: 1:2}" d/[ab]?.* $((${#a[0]} + ${#x})))
printf '%s\n' "${#b[@]}" "${b[@]}"
