x='a*b?'
a=(A 'b c' a)
set -- a bb aba
shopt -s nocaseglob
cat <(printf '%s\n' "$(printf '<%s>\n' ${w:=${x/a/<&>}} "${a[@]: 1:1}")" "$((${#@} + 1))" d/*.*)
