# Evaluate an expression on an associative integer append
rate=6
typeset -Ai tax=([may]='rate+3')
tax[may]+='rate*2'
echo "${tax[may]}"
