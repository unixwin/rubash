x='a b a'
shopt -s nocaseglob
a=('' 'a*' 'a:a')
cat <(printf '[%s]' ${x//[ab]/X} d/${u:-*}.?xt $((${#a[@]} * ${u:-3}))) <(printf '%s\n' $(($((2 + 1)) & 3)) ${x%%*a})
