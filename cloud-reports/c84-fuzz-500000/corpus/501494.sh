x='a:b:c'
s=$(printf '<%s>\n' a"$(($(printf %s $(($((${u:-1} + 1))))) * 2))"_ "${x: -1:1}" "${x@U}")
printf '%s\n' "${s//a/_}"
