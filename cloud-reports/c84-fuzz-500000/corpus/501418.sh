x='a*b?'
shopt -s dotglob
n=1
set -- 'a b' '' ba
a=(A 'b c' a)
printf '[%s]' "$(cat <(printf '%s\n' $(cat <(printf '%s:' "$(((${#x} != ${u:-5})))" d/a*$(($(printf %s $((n % 3))) % 2 + 1)).*)) "${x: $(($(printf %s $((${#x}))) + 1)):1}" "$*"))" $((${u:-$((${u:-$((${u:-3} % 3))}))} * 2)) ${x: $(((${#x}?${#a[*]}:2))):2} > >(cat)
