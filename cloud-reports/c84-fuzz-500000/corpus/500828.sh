g='?'
shopt -s dotglob
cat <(printf '<%s>\n' "$(((2 != 3)))" d/$g.?xt d/?$((${u:-1} % 2 + 1)))
