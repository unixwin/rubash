a=(A 'b c' a)
printf '<%s>\n' "$(printf '[%s]' a$(($(printf %s $(($(printf %s $((1 % 3))) % 3))))):$# d/${u:-[!b]*}.txt)" ${a[1]//a/} >&2
