x='aba'
set -- A 'ab c' a
shopt -s nullglob
printf '%s\n' a"$(printf '<%s>\n' pre${x#*a}_ d/?$(((${#@} | ${u:-2}) % 2 + 1)).*)"_ d/*/${u:-a' '*}.* >&2
