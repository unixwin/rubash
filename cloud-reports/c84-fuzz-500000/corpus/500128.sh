g='z*'
x='a b a'
a=('' 'a*' 'a:a')
set -- 'a b' '' ba
cat < <(printf '%s:' "${v:-$(printf '<%s>\n' d/$(printf %s "$g")* d/*/${u:-?[12]}.txt "${x: 1:2}")}" "${a[$(($(printf %s $((${#@}))) % 3))%3]}")
