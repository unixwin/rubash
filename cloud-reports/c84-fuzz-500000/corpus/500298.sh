shopt -s nullglob
set -- a bb aba
a=(A 'b c' a)
cat <(printf '<%s>\n' "$(cat < <(printf '%s:' ${v:-d/[ab]$(((${u:-1} < ${#@}) % 2 + 1))*} ${a[@]/#a/<&>}))" d/*/a*.*)
