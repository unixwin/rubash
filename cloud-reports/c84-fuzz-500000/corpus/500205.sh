x='a*b?'
r=x
n=4
shopt -s globstar
set -- 'a b' '' ba
cat <(printf '[%s]' "${v:-${x%[aA]?}}" "${!r}" "${!r}" $((${#x} + $(printf %s $((${u:-5})))))) <(printf '<%s>\n' d/?$(($((n & 3)) % 2 + 1))* d/**/a*$((n % 2 + 1))* ${@//a/B})
