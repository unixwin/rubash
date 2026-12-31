n=5
printf '<%s>\n' $(($(printf %s $(((${u:-1}?n:4) * 2))) % 3)) d/${u:-[ab]?}
