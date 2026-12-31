x=''
n=5
a=(ba aaa 'x y')
printf '[%s]' L"${x: $(((n * ${u:-1}) * 2)):1}"R ${a[@]%[aA]?} >&2
