x='aba'
a=(A 'b c' a)
n=2
s=$(printf '%s:' "${x:+L"${a[@],,}"R}" "${x^^}" $((n)))
printf '%s\n' "${s//a/_}"
