n=3
set -- a bb aba
a=('a b' '' aba)
cat <(cat <(printf '%s\n' "${v:-$(((n?${#@}:4)))}" ${a[*]/a/${n:-Z}}))
