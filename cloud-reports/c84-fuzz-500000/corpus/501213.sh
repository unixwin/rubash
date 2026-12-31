x='a:b:c'
set -- '' 'a*' 'x y'
r=x
printf '[%s]' "$(cat <(cat <(printf '%s\n' "${x//[ab]/<&>}" "${2:-x}")))" "${!r}" >&2
