set -- 'a b' '' ba
a=(ba aaa 'x y')
n=1
x=''
printf '<%s>\n' "${@//a/B}" "${a[@]/a/<&>}" $((${#a[1]} - (${u:-4}?n:${#x}))) >&2
