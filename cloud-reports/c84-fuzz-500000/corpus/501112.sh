n=5
x='abBA'
set -- 'a b' '' ba
printf '%s\n' $(cat <(printf '%s:' ${u-$(($(printf %s $((n * 2))) % 3))} "$(((${#x} + (n + 1))))")) d/${u:-{a,b}*} ${2:-x} > >(cat)
