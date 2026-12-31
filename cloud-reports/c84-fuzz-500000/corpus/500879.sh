shopt -s dotglob
n=3
x='a/a.b'
cat <(printf '[%s]' ${v:-d/*/${u:-z?}} "$((n % 3))" "${x^^}")
