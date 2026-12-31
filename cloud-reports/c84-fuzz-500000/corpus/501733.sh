x=''
set -- a bb aba
b=("$(cat <(printf '[%s]' "${x/a/}" d/${u:-a*}*))" $(((0?${#@}:${u:-5}) * 2)))
printf '%s\n' "${#b[@]}" "${b[@]}"
