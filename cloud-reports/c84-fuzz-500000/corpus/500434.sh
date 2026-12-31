x=''
n=2
set -- a bb aba
shopt -s dotglob
a=(ba aaa 'x y')
s=$(printf '%s:' $(cat < <(printf '%s\n' "${#x}" "${x: -1:$(((2?n:${u:-3}) + 1))}")) "$((((n * ${#@}) < $(printf %s $((${u:-4} & 3))))))" d/a*$((${#a[*]} % 2 + 1)).txt)
printf '%s\n' "${s//a/_}"
