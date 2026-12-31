x='a/a.b'
r=x
printf '<%s>\n' "${!r}" ${x/[ab]/${n:-Z}} $((${#x} + (${#x} * 4)))
