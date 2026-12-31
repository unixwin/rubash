g='a?'
x='a b a'
cat < <(printf '%s:' "$(printf '[%s]' $((3 % 3)) d/*/$(printf %s "$g").* "${x: -1:$(((0 == ${u:-5}) * 2))}")" d/?[12])
