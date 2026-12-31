x='a  B'
r=x
a=(ba aaa 'x y')
n=4
printf '<%s>\n' L$(printf '<%s>\n' "${!r}" ${a[@]/#[ab]/${n:-Z}} "$(($(($(printf %s $((${u:-2}))) & 3))))"):$# $((((${u:-5}?5:${u:-1})?${u:-3}:n) % 3)) > >(cat)
