shopt -s nullglob
x=''
cat <(printf '<%s>\n' ${v:-$(printf '[%s]' "$(cat <(printf '[%s]' d/*/{a,b}*.txt d/*/a*$((${u:-3} % 2 + 1))* ${x^a}))" "$((${#x} * 2))" > >(cat))} $((${#x} + 1)))
