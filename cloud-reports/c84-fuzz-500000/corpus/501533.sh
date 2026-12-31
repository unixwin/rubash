shopt -s globstar
a=('a b' '' aba)
n=4
printf '<%s>\n' d/**/${u:-[!b]*}* "${a[*]/%?/$(((n != n) + 1))}" >&2
