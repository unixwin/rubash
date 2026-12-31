x=''
r=x
n=2
printf '[%s]' $(cat <(cat <(printf '[%s]' L"${!r}"R ${x: $((4)):1}))) "$((((n * ${u:-3}) + n) & 3))"
