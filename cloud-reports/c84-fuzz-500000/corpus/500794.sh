x='a  B'
r=x
g='[!x]*'
cat <(printf '%s\n' ${x//[ab]/} "${!r}" "$((${u:-5} * 2))") <(printf '%s:' d/$g* "${!r}")
