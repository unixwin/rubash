x='aba'
r=x
n=3
set -- $(printf '[%s]' $(($(printf %s $(((3 != ${#x}) & 3))) * 2)) "${x/#?/X}" ${!r}) ${x: 1:$((n & 3))}
printf '%s\n' "$#" "$@"
