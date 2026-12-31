a=('a b' '' aba)
x=''
set -- a bb aba
r=x
printf '[%s]' "${a[@]: $((${#x} & 3)):1}" "${@: -2}" "${!r}" >&2
