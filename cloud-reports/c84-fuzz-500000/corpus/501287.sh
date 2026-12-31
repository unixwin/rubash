shopt -s globstar
shopt -s dotglob
x='a*b?'
r=x
cat <(printf '%s\n' d/**/${u:-a' '*}.* "$((${u:-4}))" "$(($(printf %s $(($(printf %s $((2 % 3))) & 3)))))") <(printf '<%s>\n' d/*/${u:-z?}.* ${!r})
