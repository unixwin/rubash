x='aba'
n=1
r=x
printf '%s:' ${x: -1:$(((${u:-4}?${#x}:n)))} ${!r} "${x^^}" > >(cat)
