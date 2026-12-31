x='Az ab'
set -- a bb aba
printf '[%s]' ${u-L"$(cat <(printf '<%s>\n' d/${u:-a' '*}.?xt "${x//?/<&>}"))":$#} ${2:-x}
