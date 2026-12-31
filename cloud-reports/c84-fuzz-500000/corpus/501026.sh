g='a*'
x='a*b?'
p='a?'
n=5
printf '%s\n' ad/*/$(printf %s "$g").txt:$# "${x/%$p/$(($(printf %s $((n))) % 3))}"
