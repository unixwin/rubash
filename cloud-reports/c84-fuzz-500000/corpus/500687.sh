a=('' 'a*' 'a:a')
p='a'
shopt -s globstar
b=("$(printf '%s:' d/*/a*$((4 % 2 + 1)).txt "${a[@]//$p/}" d/**/[ab]$((${u:-3} % 2 + 1)).txt)" "$(($((1 + 1)) + 1))")
printf '%s\n' "${#b[@]}" "${b[@]}"
