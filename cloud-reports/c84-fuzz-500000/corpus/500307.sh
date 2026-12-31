x='a:b:c'
r=x
set -- a bb aba
a=('a b' '' aba)
g='z*'
cat <(printf '[%s]' $(cat <(printf '<%s>\n' "$(printf '%s\n' "${!r}" "$((${#@}))")" d/*/${u:-*}.txt "${#x}")) ${a[$((0 + 1))%3]} d/$g*)
