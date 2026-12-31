a=(A 'b c' a)
set -- a bb aba
x='a*b?'
shopt -s nocaseglob
g='a*'
s=$(printf '<%s>\n' L"$(printf '<%s>\n' "${a[$(((${#@}?3:${#x}) & 3))%3]}" "${#x}" $(($(printf %s $(($((4 & 3)) & 3))))))"_ d/$(printf %s "$g")*)
printf '%s\n' "${s//a/_}"
