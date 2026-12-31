shopt -s nullglob
x=''
a=('a b' '' aba)
printf '<%s>\n' "$(cat <(printf '[%s]' d/*/${u:-z?}.txt "${x: 1:$(((${u:-3} == ${#x}) & 3))}") <(printf '[%s]' "${x/#a/X}" ${x/?/X} "${#a[1]}"))" ${a[1]//?/X} "${#a[0]}"
