a=(A 'b c' a)
set -- A 'ab c' a
printf '%s:' L"${#a[1]}":$# d/?[12] ${a[@]//a/${n:-Z}} $((${#a[0]} + ${#@})) > >(cat)
