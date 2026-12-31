n=2
set -- A 'ab c' a
x='a b a'
r=x
printf '%s\n' ${w:=$(((${u:-$((${u:-3}))} > $(printf %s $((n)))) % 3))} $((${#@} & 3)) ${!r} > >(cat)
