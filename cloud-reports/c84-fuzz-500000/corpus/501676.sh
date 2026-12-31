x='a b a'
a=(A 'b c' a)
set -- a bb aba
set -- "$(cat < <(printf '<%s>\n' L"${x/%a/X}"R ${a[$((${u:-4} % 3))%3]} "${@: -2}"))" "${#x}"
printf '%s\n' "$#" "$@"
