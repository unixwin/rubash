set -- a bb aba
cat <(printf '<%s>\n' "${v:-d/.**}" d/*/[ab]$((${#@} % 2 + 1)).*)
