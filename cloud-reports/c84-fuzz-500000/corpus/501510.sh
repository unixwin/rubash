shopt -s dotglob
a=(A 'b c' a)
x=''
r=x
set -- '' 'a*' 'x y'
for i in d/*/${u:-a*}* "${a[@]/%a/<&>}" "${!r}" $((${#a[1]} + ${#@})); do printf '<%s>\n' "$i"; done
