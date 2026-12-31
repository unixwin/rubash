x='a  B'
a=('a b' '' aba)
printf '%s:' "${x/%a/$(($(printf %s $((${#a[0]} + 1)))))}" ${a[1]/%?/${n:-Z}} >&2
