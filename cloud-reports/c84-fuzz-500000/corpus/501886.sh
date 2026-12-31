shopt -s globstar
a=('' 'a*' 'a:a')
b=(d/**/[ab]$((5 % 2 + 1)).* "${#a[0]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
