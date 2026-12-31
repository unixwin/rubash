x='abBA'
n=3
printf '[%s]' $(cat <(printf '%s:' "${x: -1:$((n))}" "${x/?/<&>}")) "${x/?/<&>}" "${x^^}" > >(cat)
