a=('' 'a*' 'a:a')
shopt -s globstar
printf '[%s]' $(cat <(cat <(printf '<%s>\n' $(printf '<%s>\n' ${a[1]//a/X} d/a' '**) "$((($((${u:-1})) != $((4 * 2))) * 2))" "${#a[@]}"))) d/**/${u:-a' '*}.?xt d/[ab]$((${u:-3} % 2 + 1))
