set -- a bb aba
x='a b a'
cat <(printf '%s\n' L"${2:-x}"R ${x: -1:1} ${x#[aA]?} $((${#x} + (${u:-1} - ${u:-3}))))
