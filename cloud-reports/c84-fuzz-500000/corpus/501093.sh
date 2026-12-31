x='a:b:c'
a=('a b' '' aba)
set -- A 'ab c' a
cat <(cat <(printf '<%s>\n' "$(printf '%s\n' "${u:-${x/[ab]/${n:-Z}}}" "${a[$((5 % 3))%3]}")" d/${u:-a' '*} $*))
