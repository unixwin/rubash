set -- a bb aba
cat <(printf '[%s]' "$((${u:-$((${u:-3} + 1))} * 2))" d/${u:-[ab]?} ${@//a/B})
