a=2 b=4
let '(a-=2) ? b++ : (b--, a=b++, a+b)'
rc=$?
printf 'rc=%s a=%s b=%s\n' "${rc}" "${a}" "${b}"
