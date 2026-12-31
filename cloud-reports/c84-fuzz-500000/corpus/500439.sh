set -- a bb aba
x='aba'
r=x
n=1
a=(A 'b c' a)
printf '<%s>\n' $(printf '%s\n' $(((${#@}?${#x}:${u:-4}))) "${!r}" d/[ab]$(((4 | n) % 2 + 1))) ${#a[*]} >&2
