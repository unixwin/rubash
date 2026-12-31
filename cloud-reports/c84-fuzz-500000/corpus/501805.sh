a=('' 'a*' 'a:a')
x='a*b?'
shopt -s globstar
g='a*'
cat <(printf '[%s]' "$(printf '%s\n' "${a[1]: -1:1}" ${#x} "${a[@]^^}")" d/**/$(printf %s "$g")) <(printf '[%s]' "$((((${#a[@]} * ${u:-1})?${#a[0]}:${#a[@]})))" d/$g)
