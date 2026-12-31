shopt -s dotglob
x='a:b:c'
set -- a bb aba
n=4
printf '[%s]' d/a** "${#x}" ${x/%?/<&>} $((${#x} * (${#@} - n))) >&2
