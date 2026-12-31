set -- A 'ab c' a
x='a/a.b'
printf '%s\n' ${@: -2} "$(($((${#x} & 3)) + 1))" "${2:-x}"
