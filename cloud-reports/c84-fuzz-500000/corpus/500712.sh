set -- 'a b' '' ba
shopt -s globstar
x='a:b:c'
p='a?'
a=('a b' '' aba)
for i in "$(cat <(printf '%s:' "${@: -2}" d/**/[ab]$((5 % 2 + 1)).*))" "${x/#$p/X}" "${a[1]#[aA]?}"; do printf '<%s>\n' "$i"; done
