x='abBA'
set -- 'a b' '' ba
for i in L"$(printf '%s:' ${x: -1:2} "$((1))")"R "${x%%a*}" ${@: -2}; do printf '<%s>\n' "$i"; done
