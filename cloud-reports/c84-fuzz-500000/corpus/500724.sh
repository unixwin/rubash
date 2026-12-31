set -- 'a b' '' ba
a=('a b' '' aba)
x='a b a'
shopt -s globstar
g='[!x]*'
n=1
r=x
printf '<%s>\n' "$(cat <(printf '%s:' "$(cat <(cat <(printf '%s:' "${@:1:2}" ${a[1]/?/} ${x^^})))" d/**/$(printf %s "$g")* "${a[$((${u:-$((n * 2))} + 1))%3]}") <(printf '<%s>\n' "$((($(printf %s $((${u:-1}))) ^ 0) + 1))" $((n * 2)) "${#@}"))" "${!r}" "${!r}"
