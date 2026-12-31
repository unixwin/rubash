# Show canonical option order for a locked exported integer array
typeset -xria nums=([7]='6+4' [2]=9)
declare -p nums
