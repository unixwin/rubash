g='[ab]?'
x='a*b?'
shopt -s globstar
n=5
printf '%s:' d/$(printf %s "$g").?xt $((($(printf %s $((${#x} + 1))) * ${#x}))) d/**/?$((n % 2 + 1))* >&2
