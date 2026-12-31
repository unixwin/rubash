x='a:b:c'
r=x
g='z*'
a=(ba aaa 'x y')
set -- 'a b' '' ba
printf '[%s]' "$(printf '%s:' "${!r}" d/*/$(printf %s "$g").txt "${a[@]^^}")" "${x: $(((0 + ${#a[*]}) % 3)):$(((${#@} < 5) + 1))}"
