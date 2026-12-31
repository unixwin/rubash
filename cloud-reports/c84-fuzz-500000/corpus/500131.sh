x='a:b:c'
set -- '' 'a*' 'x y'
p='?b*'
shopt -s globstar
g='?'
b=("$(printf '<%s>\n' "${x:+$*}" "${x%$p}" $((0)))" d/**/$(printf %s "$g").*)
printf '%s\n' "${#b[@]}" "${b[@]}"
