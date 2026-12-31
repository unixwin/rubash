shopt -s dotglob
cat < <(printf '%s:' "${v:-d/${u:-a*}}" $((0 + 1)))
