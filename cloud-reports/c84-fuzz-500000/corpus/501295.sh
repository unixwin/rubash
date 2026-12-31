n=2
a=(ba aaa 'x y')
shopt -s nullglob
cat <(cat <(printf '%s:' L"${v:-$((${u:-$(($((n + 1)) * 2))} % 3))}"_ "${#a[@]}" d/*/[!b]*.*))
