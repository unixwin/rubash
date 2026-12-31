a=('' 'a*' 'a:a')
x='aba'
n=3
shopt -s globstar
b=($(printf '%s:' ${a[*]@Q} "$((($(printf %s $((${#x}))) == (${u:-5}?n:n))))" d/**/${u:-?[12]}.txt) "${x//?/<&>}" "${#a[*]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
