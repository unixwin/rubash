x='a:b:c'
set -- A 'ab c' a
shopt -s nullglob
printf '%s\n' "$(cat <(printf '[%s]' "${x/[ab]/${n:-Z}}" "${#@}" $((${u:-4}))))" d/${u:-?[12]}.* "$(((${#@}?${u:-4}:5) % 3))" >&2
