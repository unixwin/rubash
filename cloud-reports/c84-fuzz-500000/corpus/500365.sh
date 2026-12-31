a=('' 'a*' 'a:a')
x=''
p='a'
set -- 'a b' '' ba
cat <(printf '%s:' "$(cat <(cat <(printf '<%s>\n' "${u:-${a[@]/%[ab]/$((${u:-4} * 2))}}" "${x/$p/<&>}")))" "${2:-x}")
