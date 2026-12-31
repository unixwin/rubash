x='a/a.b'
r=x
shopt -s dotglob
set -- a bb aba
printf '%s\n' ${w:=${!r}} d/*/a*.txt $((${#@} * ${u:-$((5 + 1))}))
