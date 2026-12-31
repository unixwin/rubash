x='a:b:c'
a=('a b' '' aba)
n=1
printf '%s\n' "$(cat <(printf '%s:' ${x#a*} d/[!b]*.txt))" "${x//a/$((2 & 3))}" "${a[1]: $((${u:-$((n % 3))} & 3)):$((n))}"
