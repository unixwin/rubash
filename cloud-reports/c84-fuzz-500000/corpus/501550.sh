x='aba'
n=3
cat <(printf '<%s>\n' "${x^^}" "$(($(($(printf %s $((n * 2))) + 1)) & 3))")
