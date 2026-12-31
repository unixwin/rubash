x='a/a.b'
cat <(printf '<%s>\n' L"$(printf '[%s]' ${x,,} "${x/#[ab]/X}")":$# d/a*$(($((${u:-4} * 2)) % 2 + 1)))
