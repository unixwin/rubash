x='a*b?'
n=1
p='a*'
shopt -s nullglob
g='[ab]?'
set -- a bb aba
a=('' 'a*' 'a:a')
cat <(printf '<%s>\n' "$(printf '%s:' "${v:-${v:-${x: $(((n != 3) & 3)):1}}}" "${x%$p}")" d/*/$g.txt "${@//a/B}") <(printf '%s\n' $((((n?${u:-2}:0) | ${u:-$((n + 1))}) & 3)) ${a[*]/%$p/<&>})
