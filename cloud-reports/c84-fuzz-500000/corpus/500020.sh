x='a/a.b'
shopt -s globstar
g='[ab]?'
a=('' 'a*' 'a:a')
s=$(printf '<%s>\n' "${v:-$(cat <(printf '%s\n' "${#x}" "$((${u:-$((1 * 2))} & 3))" d/**/$(printf %s "$g").txt))}" "${#a[*]}")
printf '%s\n' "${s//a/_}"
