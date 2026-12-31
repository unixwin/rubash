a=(ba aaa 'x y')
x=''
cat <(printf '[%s]' "${#a[@]}" "${x/%a/${n:-Z}}" "${#a[@]}" $((${#a[1]} + $(printf %s $((1 * 2))))))
