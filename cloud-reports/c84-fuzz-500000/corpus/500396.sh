n=3
set -- a bb aba
shopt -s nocaseglob
s=$(printf '%s:' "$(cat <(cat <(printf '%s:' $(($(((n + ${u:-5}) + 1)) & 3)) "$(($(((n == ${#@}) & 3))))" ${@//a/B})))" d/*/z?.?xt)
printf '%s\n' "${s//a/_}"
