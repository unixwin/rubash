a=(ba aaa 'x y')
printf '%s:' "$(($(((1 == 5) % 3)) + 1))" ${a[*]/#[ab]/X}
