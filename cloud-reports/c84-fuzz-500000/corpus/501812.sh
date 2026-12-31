x='abBA'
g='[ab]?'
b=(L"${x: -1:1}":$# d/$(printf %s "$g").?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
