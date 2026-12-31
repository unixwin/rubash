x=''
shopt -s nullglob
printf '%s\n' $(cat <(printf '[%s]' "${x^^}" "${x^a}" d/${u:-[ab]?}.*)) ${x: 1:1} d/[ab]$((${u:-$((1 * 2))} % 2 + 1)).*
