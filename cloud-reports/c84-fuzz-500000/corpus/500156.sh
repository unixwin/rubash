a=('' 'a*' 'a:a')
n=1
shopt -s globstar
g='*'
for i in "$(printf '%s\n' L"${a[@]: $((n * 2)):1}"R "${a[1]/%?/}")" d/**/$g "${a[*]##a*}"; do printf '<%s>\n' "$i"; done
