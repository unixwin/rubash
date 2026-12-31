x='aba'
p='a*'
cat < <(printf '<%s>\n' "${u-${x}}" "$(($(printf %s $(((${u:-5} > ${u:-3})))) * 2))" "${x##$p}")
