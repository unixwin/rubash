x='aba'
s=$(printf '%s:' "${x: -1:$((${u:-3} + 1))}" "${x^^}")
printf '%s\n' "${s//a/_}"
