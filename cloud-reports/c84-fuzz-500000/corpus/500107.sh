a=('' 'a*' 'a:a')
x='Az ab'
r=x
printf '[%s]' L"${a[@]/%[ab]/$((4 & 3))}"R "${!r}" >&2
