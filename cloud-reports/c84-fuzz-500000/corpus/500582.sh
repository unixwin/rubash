a=('' 'a*' 'a:a')
set -- A 'ab c' a
shopt -s dotglob
g='?'
set -- $(((${u:-4} < (${#a[1]} * ${#@})) * 2)) d/a' '** d/*/$g
printf '%s\n' "$#" "$@"
