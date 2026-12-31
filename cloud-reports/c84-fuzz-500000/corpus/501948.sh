x='a*b?'
r=x
a=(A 'b c' a)
n=4
set -- a bb aba
b=($(printf '[%s]' $(cat <(printf '%s:' "${!r}" ${a[1]: -1:$(((${#x} < n) + 1))})) "${@:1:2}" "${#a[@]}") "${x%a*}" "${!r}")
printf '%s\n' "${#b[@]}" "${b[@]}"
