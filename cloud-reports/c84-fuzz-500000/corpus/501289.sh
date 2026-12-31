shopt -s nullglob
printf '<%s>\n' d/${u:-a' '*}.* d/*/?$((${u:-2} % 2 + 1))
