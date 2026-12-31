a=('' 'a*' 'a:a')
n=5
shopt -s dotglob
g='[ab]?'
cat <(printf '%s\n' "${v:-${w:=d/${u:-?[12]}.txt}}" ${a[$(((${#a[*]} * n) % 3))%3]}) <(printf '%s\n' d/$(printf %s "$g")* "$((3))")
