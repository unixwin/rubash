x='a  B'
a=('a b' '' aba)
set -- A 'ab c' a
printf '[%s]' "$((${#x}))" "${#a[1]}" $*
