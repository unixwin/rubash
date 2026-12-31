set -- A 'ab c' a
x='a:b:c'
p='a?'
printf '[%s]' "$(printf '%s:' "${2:-x}" $*)" ${x%%$p}
