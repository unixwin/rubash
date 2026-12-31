shopt -s dotglob
n=1
cat < <(printf '<%s>\n' "${v:-d/[ab]?}" $((${u:-$(((${u:-1} ^ n)))} * 2)))
